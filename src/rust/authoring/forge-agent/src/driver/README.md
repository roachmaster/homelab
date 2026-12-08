# forge-agent-driver

The Forge agent-driver fixture benchmark (S7 port of
src/resources/deploy/mission-control/agent-driver/): a small command grammar that
translates to fixed argv vectors (command_policy) and a benchmark
that compares independent Forge chat responses on fixed command
fixtures (benchmark). Runs on Mission Control as root under the
dedicated forge-agent-driver account. Build the Unix CLI with
`cargo build --manifest-path src/rust/authoring/Cargo.toml -p forge-agent --features driver --bin forge-agent-driver`.
The default binary for the package remains `forge-agent`.
