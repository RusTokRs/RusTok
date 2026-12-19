use super::category_image_native::AdminCategoryImage;

pub(crate) async fn request(
    token: Option<String>,
    tenant_slug: Option<String>,
    tenant_id: String,
    actor_id: String,
    locale: String,
    category_id: String,
    change: Option<(String, Option<String>)>,
) -> Result<AdminCategoryImage, ()> {
    #[cfg(any(feature = "ssr", feature = "hydrate"))]
    {
        use super::category_image_native::{
            CategoryImageSelection, product_admin_category_image, product_admin_set_category_image,
        };
        let _ = (token, tenant_slug);
        match change {
            None => product_admin_category_image(tenant_id, actor_id, locale, category_id).await,
            Some((revision, media)) => {
                product_admin_set_category_image(
                    tenant_id,
                    actor_id,
                    locale,
                    category_id,
                    revision,
                    media.map_or(CategoryImageSelection::Clear, |media_id| {
                        CategoryImageSelection::Assign { media_id }
                    }),
                )
                .await
            }
        }
        .map_err(|_| ())
    }
    #[cfg(not(any(feature = "ssr", feature = "hydrate")))]
    {
        use serde::Deserialize;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Image {
            category_id: String,
            image_media_id: Option<String>,
            revision: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Response {
            #[serde(alias = "setProductCategoryImage")]
            product_category_image: Image,
        }
        let _ = (tenant_id, actor_id);
        let (query, vars) = match change {
            None => (
                "query ProductCategoryImage($locale: String!, $categoryId: UUID!) { productCategoryImage(locale: $locale, categoryId: $categoryId) { categoryId imageMediaId revision } }",
                serde_json::json!({"locale": locale, "categoryId": category_id}),
            ),
            Some((revision, image)) => (
                "mutation SetProductCategoryImage($locale: String!, $categoryId: UUID!, $revision: String!, $image: UUID) { setProductCategoryImage(locale: $locale, categoryId: $categoryId, expectedRevision: $revision, imageMediaId: $image) { categoryId imageMediaId revision } }",
                serde_json::json!({"locale": locale, "categoryId": category_id, "revision": revision, "image": image}),
            ),
        };
        let response: Response =
            super::graphql_adapter::request(query, Some(vars), token, tenant_slug)
                .await
                .map_err(|_| ())?;
        let image = response.product_category_image;
        Ok(AdminCategoryImage {
            category_id: image.category_id,
            image_media_id: image.image_media_id,
            revision: image.revision,
        })
    }
}
