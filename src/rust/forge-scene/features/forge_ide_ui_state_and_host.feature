Feature: Forge IDE UI and loopback web host enforce token lifetimes and active surface boundaries
  Generated main-thread glue forwards events to WASM/worker logic, discards
  stale async responses by token, exposes only active IDE surfaces, and
  serves loopback HTTP requests concurrently without head-of-line blocking.

  Scenario: Late inspection responses carrying a superseded request token are discarded
    Given the IDE worker state machine can issue a fresh monotonic token and deadline for each request
    When a user triggers a second refresh before the first response returns and the older reply arrives late
    Then the state machine ignores the stale token and keeps the newer loading or settled view intact

  Scenario: Request deadline expiry transitions loading views cleanly without claiming remote cancellation
    Given the IDE state machine can track client-side request deadlines independently of server execution
    When an admitted request exceeds its deadline without a valid report
    Then the view transitions to timed-out diagnostic state without falsely reporting that remote work was rolled back

  Scenario: Navigation exposes active surfaces and keeps legacy Chat and Mail quarantined
    Given the IDE shell can render the catalog of active application surfaces
    When the shell initializes at the root route
    Then Agents opens by default alongside Workbench, Home, and Design while quarantined Chat and Mail surfaces stay inactive

  Scenario: Browser caller context cannot impersonate the web host's mTLS service certificate
    Given forge-ide-web-host can separate browser session admission from outbound mTLS client credentials
    When a browser request supplies forged TLS or internal header fields
    Then the host strips or rejects untrusted headers and enforces user authorization before relaying over mTLS

  Scenario: Loopback web host serves static assets while a slow upstream relay is in flight
    Given forge-ide-web-host can dispatch HTTP connections across a bounded worker thread pool
    When one client holds a slow upstream relay request and a second client requests WASM or CSS assets
    Then the asset request completes promptly without blocking behind the slow relay connection
