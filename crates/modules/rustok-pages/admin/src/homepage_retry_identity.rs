//! Caller-owned identity for one logical homepage write, following Product's
//! lifecycle retry identity: retain on unknown outcome, rotate for new intent.
use crate::homepage_admin::Scope;
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct HomepageRetryIdentity<I> {
    pending: Option<(Scope, I, Uuid)>,
}
impl<I> Default for HomepageRetryIdentity<I> {
    fn default() -> Self {
        Self { pending: None }
    }
}
impl<I: Clone + PartialEq> HomepageRetryIdentity<I> {
    pub(crate) fn key_for(&mut self, scope: &Scope, intent: &I) -> Uuid {
        if let Some((owner, existing, key)) = &self.pending
            && owner == scope
            && existing == intent
        {
            return *key;
        }
        let key = Uuid::new_v4();
        self.pending = Some((scope.clone(), intent.clone(), key));
        key
    }
    pub(crate) fn clear_if_key_matches(&mut self, key: Uuid) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(_, _, pending)| *pending == key)
        {
            self.pending = None;
        }
    }
}
