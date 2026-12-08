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
    tagged = os.environ["RUSTOK_STOREFRONT_PROBE_PRODUCT"]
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
            result = json.load(response)
        return result, round((time.monotonic() - started) * 1000, 2)

    graphql, graphql_ms = post(
        "/api/graphql",
        "application/json",
        json.dumps({"query": """
            {
                storefrontProductCatalog(locale: "de", filter: { page: 1, perPage: 12 }) {
                    items { id title handle tags vendor productType }
                    total page perPage hasNext
                }
            }
        """}).encode(),
    )
    native, native_ms = post(
        "/api/fn/product/storefront/catalog-list",
        "application/x-www-form-urlencoded",
        b"locale=de&page=1",
    )
    require(not graphql.get("errors"), "the unfiltered GraphQL list returned an error")
    page = graphql["data"]["storefrontProductCatalog"]
    for key, expected in {"total": 2, "page": 1, "perPage": 12, "hasNext": False}.items():
        require(native[key] == page[key] == expected, f"unexpected catalog metadata: {key}")
    keys = ("id", "title", "handle", "tags", "vendor", "productType")
    require(
        [tuple(item[key] for key in keys) for item in native["items"]]
        == [tuple(item[key] for key in keys) for item in page["items"]],
        "the two Direct callers returned different catalog lists or ordering",
    )
    require(len(page["items"]) == 2, "expected exactly two products")
    require(
        any(item["id"] == tagged and item["tags"] == ["Remote tag"] for item in page["items"]),
        "the localized first page did not include the expected Product and tag",
    )
    Path(os.environ["M7_DIRECT_BASELINE_OUTPUT"]).write_text(
        json.dumps({
            "graphql_http_ms": graphql_ms,
            "native_http_ms": native_ms,
            "total": page["total"],
            "requested_locale": "de",
            "fallback_locale": "en",
            "search": None,
        }) + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
