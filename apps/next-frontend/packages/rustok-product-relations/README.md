# @rustok/product-relations-frontend

Next storefront presentation owned by Product Relations. Product detail composes the
server-rendered Related Products section below the buyer. It reads the tenant's effective
Product and Product Relations availability before querying the ordered owner cards.
Empty, disabled and unavailable recommendations do not interfere with viewing or buying
the primary Product. Cards reuse the Product presentation and canonical route, pass only
the validated currency context, and show no price because this projection owns no price.

Product detail displays **Accessories** separately from **Related products**.
Both read the merchant’s saved group order; an empty group does not render.
