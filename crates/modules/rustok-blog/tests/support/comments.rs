//! Fake remote Comments port shared by Blog projection integration tests.
use async_trait::async_trait;
use rustok_api::PortError;
use rustok_comments::{
    CommentsThreadPort, CommentsThreadRequest, CommentsThreadResponse, CommentsThreadTransport,
    remote_comments_thread_port,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Default)]
#[allow(dead_code)] // Shared by integration test targets that exercise comment counts.
pub struct FixedCommentsThreadTransport {
    counts: Mutex<HashMap<(Uuid, Uuid), u64>>,
}

#[allow(dead_code)] // Shared by integration test targets that exercise comment counts.
impl FixedCommentsThreadTransport {
    pub fn set_count(&self, tenant_id: Uuid, post_id: Uuid, count: u64) {
        self.counts
            .lock()
            .expect("Comments test state")
            .insert((tenant_id, post_id), count);
    }
}

#[async_trait]
impl CommentsThreadTransport for FixedCommentsThreadTransport {
    async fn execute(
        &self,
        request: CommentsThreadRequest,
    ) -> Result<CommentsThreadResponse, PortError> {
        let (tenant_id, post_id) = match request {
            CommentsThreadRequest::ListPublicCommentsForTarget {
                context, target_id, ..
            } => (
                Uuid::parse_str(&context.tenant_id).unwrap_or_else(|_| Uuid::nil()),
                target_id,
            ),
            _ => {
                return Ok(CommentsThreadResponse::CommentsPage {
                    items: Vec::new(),
                    total: 0,
                });
            }
        };
        let total = self
            .counts
            .lock()
            .expect("Comments test state")
            .get(&(tenant_id, post_id))
            .copied()
            .unwrap_or(0);
        Ok(CommentsThreadResponse::CommentsPage {
            items: Vec::new(),
            total,
        })
    }
}

#[allow(dead_code)] // Shared by integration test targets that exercise comment counts.
pub fn comments_port() -> (
    Arc<dyn CommentsThreadPort>,
    Arc<FixedCommentsThreadTransport>,
) {
    let transport = Arc::new(FixedCommentsThreadTransport::default());
    (remote_comments_thread_port(transport.clone()), transport)
}
