//! Process ownership + busy / approval teardown guards (ADR-0019 §2b / T3).

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApprovalHandle(pub String);

/// Node-side ownership ledger for one ephemeral run.
#[derive(Debug, Default)]
pub struct ProcessOwnership {
    busy_turns: u32,
    pending_delivery: bool,
    live_approvals: HashSet<ApprovalHandle>,
    torn_down: bool,
    process_alive: bool,
}

impl ProcessOwnership {
    pub fn mark_spawned(&mut self) {
        self.process_alive = true;
        self.torn_down = false;
    }

    pub fn begin_turn(&mut self) {
        self.busy_turns = self.busy_turns.saturating_add(1);
    }

    pub fn end_turn(&mut self) {
        self.busy_turns = self.busy_turns.saturating_sub(1);
    }

    pub fn set_pending_delivery(&mut self, pending: bool) {
        self.pending_delivery = pending;
    }

    pub fn register_approval(&mut self, handle: ApprovalHandle) {
        self.live_approvals.insert(handle);
    }

    pub fn clear_approval(&mut self, handle: &ApprovalHandle) {
        self.live_approvals.remove(handle);
    }

    /// Cancel all live approvals (session release / Reject / process death).
    pub fn cancel_all_approvals(&mut self) -> Vec<ApprovalHandle> {
        self.live_approvals.drain().collect()
    }

    pub fn can_teardown(&self) -> bool {
        !self.torn_down
            && self.busy_turns == 0
            && !self.pending_delivery
            && self.live_approvals.is_empty()
    }

    pub fn mark_torn_down(&mut self) {
        self.torn_down = true;
        self.process_alive = false;
        self.busy_turns = 0;
        self.pending_delivery = false;
        self.live_approvals.clear();
    }

    pub fn is_torn_down(&self) -> bool {
        self.torn_down
    }

    pub fn process_alive(&self) -> bool {
        self.process_alive
    }

    pub fn mark_process_dead(&mut self) {
        self.process_alive = false;
        let _ = self.cancel_all_approvals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_teardown_while_busy_or_approval_live() {
        let mut ownership = ProcessOwnership::default();
        ownership.mark_spawned();
        ownership.begin_turn();
        assert!(!ownership.can_teardown());
        ownership.end_turn();
        ownership.register_approval(ApprovalHandle("a1".into()));
        assert!(!ownership.can_teardown());
        ownership.clear_approval(&ApprovalHandle("a1".into()));
        assert!(ownership.can_teardown());
    }

    #[test]
    fn process_death_cancels_approvals() {
        let mut ownership = ProcessOwnership::default();
        ownership.mark_spawned();
        ownership.register_approval(ApprovalHandle("a1".into()));
        ownership.mark_process_dead();
        assert!(ownership.live_approvals.is_empty());
        assert!(!ownership.process_alive());
    }
}
