# @rustok/search-frontend

Next.js storefront search package for RusToK.

## Capabilities
- **Storefront Live Search**: Executes faceted catalog queries via `fetchStorefrontSearch` against the GraphQL `storefrontSearch` operation.
- **Typeahead Suggestions**: Real-time suggestion autocomplete via `fetchStorefrontSuggestions` with document link routing.
- **Filter Presets**: Dynamic surface presets (`fetchStorefrontFilterPresets`) for fast search slice filtering.
- **Catalog Facet Filtering**: Support for multi-category IDs, dynamic attribute filters, ranges (min/max), channel IDs, and sort direction.
- **Anti-Swallowing Error Propagation**: Guaranteed typed error propagation from GraphQL response errors across all query executors.

The initial result loads when the route query or request scope changes. Form
submission, preset selection, and suggestion selection submit one request each.
Only the newest result request can update the displayed snapshot.

A new request clears the previous results snapshot. When an exact response
cannot be loaded, the results panel shows a localized unavailable alert
without previous or partial counts, facets or items. Only a successful
zero-match response renders the no-results state.

Use `/search?scope=catalog&q=...` for the explicitly composed Product
pilot. The page keeps stock, pagination and SKU-axis selections in the URL
and calls only `storefrontProductCatalogSearch`. The deployed host must
admit the pilot; this selector does not enable it. Without `scope=catalog`,
the ordinary Search surface is unchanged.
