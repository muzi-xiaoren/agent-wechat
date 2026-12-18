---
"@agent-wechat/cli": patch
"@agent-wechat/rust-crates": patch
"@agent-wechat/shared": patch
---

Emit `moment.deleted` with the decimal `momentId` when a retrieved Moments page or detail explicitly flags a stored post as deleted. Notifications are deduplicated during receipt retention. A missing entry or failed read does not emit the event. This does not poll for deletions.
