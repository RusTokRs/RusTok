use super::*;

impl PostService {
    pub async fn get_posts_by_tag(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        tag: String,
        after: Option<String>,
        per_page: u32,
    ) -> BlogResult<PostListResponse> {
        let query = PostListQuery {
            tag: Some(tag),
            after,
            per_page: Some(per_page),
            ..Default::default()
        };
        self.list_posts(storage, security, query).await
    }

    pub async fn get_posts_by_category(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        category_id: Uuid,
        after: Option<String>,
        per_page: u32,
    ) -> BlogResult<PostListResponse> {
        let query = PostListQuery {
            category_id: Some(category_id),
            after,
            per_page: Some(per_page),
            ..Default::default()
        };
        self.list_posts(storage, security, query).await
    }

    pub async fn get_posts_by_author(
        &self,
        storage: rustok_api::StorageScope,
        security: SecurityContext,
        author_id: Uuid,
        after: Option<String>,
        per_page: u32,
    ) -> BlogResult<PostListResponse> {
        let query = PostListQuery {
            author_id: Some(author_id),
            after,
            per_page: Some(per_page),
            ..Default::default()
        };
        self.list_posts(storage, security, query).await
    }
}
