//! A fake partner: it answers from a script and records what it was sent.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use labelkit_server::{PartnerClient, PartnerError, PartnerRef, StoreReport, Submission};

type Replies = HashMap<(String, PartnerRef), Result<Vec<StoreReport>, PartnerError>>;

#[derive(Default)]
pub struct FakePartner {
    /// Errors for the next submissions, in order; once empty, they succeed.
    errors: RefCell<VecDeque<PartnerError>>,
    pub sent: RefCell<Vec<Submission>>,
    reports: RefCell<Replies>,
    pub fixed_reference: Option<PartnerRef>,
}

impl FakePartner {
    pub fn fail_next(&self, error: PartnerError) {
        self.errors.borrow_mut().push_back(error);
    }

    pub fn answer(
        &self,
        tenant: &str,
        reference: &str,
        reply: Result<Vec<StoreReport>, PartnerError>,
    ) {
        self.reports
            .borrow_mut()
            .insert((tenant.into(), PartnerRef(reference.into())), reply);
    }
}

impl PartnerClient for FakePartner {
    fn submit(&self, submission: &Submission) -> Result<PartnerRef, PartnerError> {
        self.sent.borrow_mut().push(submission.clone());
        match self.errors.borrow_mut().pop_front() {
            Some(error) => Err(error),
            None => Ok(self
                .fixed_reference
                .clone()
                .unwrap_or_else(|| PartnerRef(submission.idempotency_key.clone()))),
        }
    }

    fn status(
        &self,
        tenant_id: &str,
        reference: &PartnerRef,
    ) -> Result<Vec<StoreReport>, PartnerError> {
        self.reports
            .borrow()
            .get(&(tenant_id.into(), reference.clone()))
            .cloned()
            .unwrap_or_else(|| Ok(Vec::new()))
    }
}
