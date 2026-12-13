# Event notifications and durable state

PostgreSQL owns committed task, event and lease state. A notification or
JetStream delivery can wake a consumer. The consumer reads and claims the
durable state through the runtime ports, which enforce ownership and
revision fences. Consumers that need the full recorded sequence use the
event reader and its paging contract.

The [runtime guide](../../src/rust/runtime/README.md) covers the event-store
kernel, PostgreSQL adapters and verification entry points. The
[infrastructure guide](../../src/rust/infrastructure/README.md) covers
broker provisioning and configured host composition. Inspect the selected
adapter and its configuration for delivery, retry and timeout behavior.
