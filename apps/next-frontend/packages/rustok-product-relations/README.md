# @rustok/product-relations-frontend

Next storefront presentation owned by Product Relations. Product detail composes the
server-rendered Related Products section below the buyer. It reads the tenant's effective
Product and Product Relations availability before querying the ordered owner cards.
Empty, disabled and unavailable recommendations do not interfere with viewing or buying
the primary Product. Cards reuse the Product presentation and canonical route, pass
only a single, valid currency explicitly selected in the URL, and show only the
owner's effective quote in that currency. Missing or mismatched quotes omit the
price row. An inferred buyer currency does not opt in to recommendation quotes.

Product detail displays **Accessories** separately from **Related products**.
Both read the merchant’s saved group order; an empty group does not render.

Deliberate buyer currency changes update card links immediately and hide past quotes
while the owner refreshes the rails. Each selection receives its own request identity,
so previous results cannot flash on repeated choices. A failed refresh keeps the cards
without a quote. Implicit buyer and Cart recovery currency changes do not opt in.

Focused regression (from repository root):

`npm --prefix apps/next-frontend run test:recommendations`
