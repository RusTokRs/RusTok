#!/usr/bin/env python3
"""Capture exact Direct results and bounded loopback HTTP measurements."""

from concurrent.futures import ThreadPoolExecutor
import json
import math
import os
from pathlib import Path
import time
from threading import local
from urllib.parse import urlencode, urlsplit
from urllib.request import ProxyHandler, Request, build_opener


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


PAGE_QUERY = """
    query DirectReference($locale: String!) {
        storefrontProductCatalog(locale: $locale, filter: { page: 1, perPage: 12 }) {
            items {
                id title handle tags vendor productType sellerId createdAt publishedAt
                primaryImage { mediaId url altText position }
                priceFrom { currencyCode amount compareAtAmount onSale }
            }
            total page perPage hasNext
        }
    }
"""
SAMPLE_COUNT = 40
REPETITIONS = 3
CONCURRENCY = (1, 8)


def measure_profile(request, workers):
    with ThreadPoolExecutor(max_workers=workers) as pool:
        list(pool.map(request, range(workers)))
        started = time.perf_counter()
        observations = list(pool.map(request, range(SAMPLE_COUNT)))
        duration = time.perf_counter() - started
    values = sorted(sample["http_ms"] for sample in observations)

    def nearest_rank(percentile):
        return values[math.ceil(percentile * len(values)) - 1]

    return {
        "warmups": workers,
        "sample_count": len(observations),
        "elapsed_seconds": round(duration, 6),
        "requests_per_second": round(len(observations) / duration, 3),
        "p50_http_ms": nearest_rank(0.50),
        "p95_http_ms": nearest_rank(0.95),
        "p99_http_ms": None,
        "samples": observations,
    }


def main():
    base = os.environ["RUSTOK_STOREFRONT_PROBE_API"]
    url = urlsplit(base)
    require(
        url.scheme == "http" and url.hostname == "127.0.0.1" and url.port
        and not (url.username or url.password or url.path or url.query or url.fragment),
        "M7 baseline probe requires the loopback mounted HTTP fixture",
    )
    tenant = os.environ["RUSTOK_STOREFRONT_PROBE_TENANT"]
    tagged = "8b1fb884-3513-48d0-8207-7eb5ad070001"
    global_product = "8b1fb884-3513-48d0-8207-7eb5ad070002"
    media = "8b1fb884-3513-48d0-8207-7eb5ad070100"
    require(
        os.environ["RUSTOK_STOREFRONT_PROBE_PRODUCT"] == tagged,
        "mounted host did not load the frozen Direct fixture",
    )
    thread_state = local()

    def post(path, content_type, data):
        request = Request(
            base + path,
            data=data,
            headers={
                "X-Tenant-Slug": tenant,
                "Content-Type": content_type,
                "Accept": "application/json",
            },
        )
        if not hasattr(thread_state, "opener"):
            thread_state.opener = build_opener(ProxyHandler({}))
        started = time.perf_counter()
        with thread_state.opener.open(request, timeout=3) as response:
            require(response.status == 200, f"unexpected status from {path}")
            payload = response.read()
        elapsed_ms = round((time.perf_counter() - started) * 1000, 2)
        return json.loads(payload), {"http_ms": elapsed_ms, "response_body_bytes": len(payload)}

    common = {
        "title": "Published fixture",
        "vendor": "Catalog fixture",
        "productType": "digital",
        "sellerId": None,
        "createdAt": "2026-01-01T00:00:00+00:00",
        "publishedAt": "2026-01-01T00:00:00+00:00",
        "priceFrom": None,
    }
    expected = {
        "total": 2,
        "page": 1,
        "perPage": 12,
        "hasNext": False,
        "items": [
            dict(common, id=global_product, handle=global_product, tags=[], primaryImage=None),
            dict(common, id=tagged, handle=tagged, tags=["Remote tag"], primaryImage={
                "mediaId": media,
                "url": f"/api/v1/media/{media}",
                "altText": "Remote owner image",
                "position": 0,
            }),
        ],
    }
    def request_page(caller, locale):
        if caller == "graphql":
            graphql, sample = post(
                "/api/graphql",
                "application/json",
                json.dumps({"query": PAGE_QUERY, "variables": {"locale": locale}}).encode(),
            )
            require(not graphql.get("errors"), f"GraphQL list failed: {graphql}")
            result = graphql["data"]["storefrontProductCatalog"]
        elif caller == "native":
            native, sample = post(
                "/api/fn/product/storefront/catalog-list",
                "application/x-www-form-urlencoded",
                urlencode({"locale": locale, "page": 1}).encode(),
            )
            result = {
                **{key: native[key] for key in ("total", "page", "perPage", "hasNext")},
                "items": [
                    {key: item[key] for key in expected["items"][0]} for item in native["items"]
                ],
            }
        else:
            raise ValueError(f"unknown mounted caller: {caller}")
        require(
            result == expected,
            f"{caller} ({locale}) differs from the frozen reference: {result}",
        )
        return result, sample

    page, graphql_sample = request_page("graphql", "de")
    _, native_sample = request_page("native", "de")

    facets, _ = post(
        "/api/graphql",
        "application/json",
        json.dumps({"query": """
            {
                storefrontProductCatalogFacets(locale: "de", facetCodes: ["featured"]) {
                    code totalProducts values { value count }
                }
            }
        """}).encode(),
    )
    require(not facets.get("errors"), f"separate facet request failed: {facets}")
    facet_result = facets["data"]["storefrontProductCatalogFacets"]
    require(len(facet_result) == 1, f"unexpected facet result: {facet_result}")
    facet = facet_result[0]
    facet["values"].sort(key=lambda bucket: bucket["value"])
    require(
        facet == {"code": "featured", "totalProducts": 2, "values": [
            {"value": "false", "count": 1}, {"value": "true", "count": 1},
        ]},
        f"unexpected featured facet: {facet}",
    )

    profiles = []
    profiles_in_order = [("graphql", "en"), ("native", "en"), ("graphql", "de"), ("native", "de")]
    for repetition in range(REPETITIONS):
        # Rotate cases and alternate client levels to limit order effects across trials.
        rotated = profiles_in_order[repetition:] + profiles_in_order[:repetition]
        worker_levels = CONCURRENCY if repetition % 2 == 0 else CONCURRENCY[::-1]
        for workers in worker_levels:
            for caller, locale in rotated:
                summary = measure_profile(lambda _: request_page(caller, locale)[1], workers)
                profiles.append({
                    "repetition": repetition + 1,
                    "caller": caller,
                    "requested_locale": locale,
                    "fallback_locale": "en",
                    "client_concurrency": workers,
                    **summary,
                })

    Path(os.environ["M7_DIRECT_BASELINE_OUTPUT"]).write_text(
        json.dumps({
            "graphql_http_ms": graphql_sample["http_ms"],
            "native_http_ms": native_sample["http_ms"],
            "response_body_bytes": {
                "graphql": graphql_sample["response_body_bytes"],
                "native": native_sample["response_body_bytes"],
            },
            "total": page["total"],
            "requested_locale": "de",
            "fallback_locale": "en",
            "channel": "web",
            "search": None,
            "catalog": page,
            "facets": facet_result,
            "loopback_http_profiles": profiles,
            "p99_note": "Omitted: each independent profile has only 40 samples.",
        }, indent=2) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
