#!/usr/bin/env python3
"""Compare the unfiltered first page through both mounted Direct callers."""

import json
import os
from pathlib import Path
import time
from urllib.parse import urlsplit
from urllib.request import ProxyHandler, Request, build_opener


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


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
    opener = build_opener(ProxyHandler({}))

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
        started = time.monotonic()
        with opener.open(request, timeout=3) as response:
            require(response.status == 200, f"unexpected status from {path}")
            payload = response.read()
        elapsed_ms = round((time.monotonic() - started) * 1000, 2)
        return json.loads(payload), {"http_ms": elapsed_ms, "response_body_bytes": len(payload)}

    graphql, graphql_sample = post(
        "/api/graphql",
        "application/json",
        json.dumps({"query": """
            {
                storefrontProductCatalog(locale: "de", filter: { page: 1, perPage: 12 }) {
                    items {
                        id title handle tags vendor productType sellerId createdAt publishedAt
                        primaryImage { mediaId url altText position }
                        priceFrom { currencyCode amount compareAtAmount onSale }
                    }
                    total page perPage hasNext
                }
            }
        """}).encode(),
    )
    native, native_sample = post(
        "/api/fn/product/storefront/catalog-list",
        "application/x-www-form-urlencoded",
        b"locale=de&page=1",
    )
    require(not graphql.get("errors"), "the unfiltered GraphQL list returned an error")
    page = graphql["data"]["storefrontProductCatalog"]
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
    require(page == expected, f"GraphQL catalog differs from the frozen reference: {page}")
    native_projection = {
        **{key: native[key] for key in ("total", "page", "perPage", "hasNext")},
        "items": [{key: item[key] for key in expected["items"][0]} for item in native["items"]],
    }
    require(native_projection == expected, f"native catalog differs from the reference: {native}")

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
        }, indent=2) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
