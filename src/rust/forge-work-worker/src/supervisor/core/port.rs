//! The `SupervisorPort` implementation for `SystemdSupervisor`,
//! grouped by responsibility: `argv` builds and validates the
//! supervised command, `proof` verifies and stops scopes, and
//! `supervisor_port` wires both to the port trait.

mod argv;
mod helpers;
mod proof;
mod supervisor_port;
