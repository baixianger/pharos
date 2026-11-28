CREATE TABLE session_interrupt_operations (
 operation_id TEXT PRIMARY KEY NOT NULL,
 session_id TEXT NOT NULL,
 request_id TEXT NOT NULL,
 request_fingerprint TEXT NOT NULL,
 body_fingerprint TEXT NOT NULL,
 turn_id TEXT,
 state TEXT NOT NULL CHECK(state IN ('pending','dispatching','dispatched','unknown','terminal')),
 terminal_status TEXT CHECK(terminal_status IN ('cancelled','completed','failed')),
 CHECK((state='pending' AND turn_id IS NULL AND terminal_status IS NULL) OR (state IN ('dispatching','dispatched','unknown') AND turn_id IS NOT NULL AND terminal_status IS NULL) OR (state='terminal' AND turn_id IS NOT NULL AND terminal_status IS NOT NULL)),
 FOREIGN KEY(session_id,request_id) REFERENCES session_request_receipts(session_id,request_id)
);
CREATE UNIQUE INDEX session_interrupt_claim ON session_interrupt_operations(session_id,request_id,turn_id) WHERE turn_id IS NOT NULL;
