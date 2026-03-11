# Pre-existing Temper Platform Bugs Found During Newton QA

Found during Phase 1 integration testing on 2026-03-11.

## Bug 1 (Minor): Guard failure returns misleading state error

**Symptom:** `SubmitOrder` on an order with 0 items returns:
> "Action 'SubmitOrder' not valid from state 'Draft'"

**Expected:**
> "Guard not satisfied: items > 0"

**Impact:** Developer confusion — the action IS valid from Draft, it's the guard that fails.
**Location:** Likely in the EntityActor HTTP response path when a guard rejects an action.

## Bug 2 (Major): `temper verify` panics on invalid IOA spec

**Symptom:** `temper verify` with a malformed/invalid `.ioa.toml` panics with a full stack trace
from `builder.rs:23` instead of returning a clean error message.

**Expected:** Structured error output identifying the specific validation failure.
**Impact:** Poor developer experience; any spec error produces a crash-style output.

## Lint Note

`temper init` generated scaffold still mentions "Add TLA+ specs" — should say "IOA TOML specs".
TLA+ is legacy (`#[cfg(test)]` only per CLAUDE.md).
