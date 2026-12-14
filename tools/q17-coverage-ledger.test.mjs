#!/usr/bin/env node
/**
 * Unit tests for tools/q17-coverage-ledger.mjs (built-in node:test, zero external deps).
 */

import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';

import {
  buildPeerIgnore,
  buildScenarioLedger,
  extractCargoGroupsFromPlan,
  parseAndValidatePeerCoverage,
  parseSimpleYaml,
  parseWorkspaceTestLog,
  strict85Shortfall,
  unionAndReconcile,
} from './q17-coverage-ledger.mjs';

test('parses real affected-plan.yaml and extracts cargo groups', () => {
  const sample = `
allowed_edge_kinds:
- asset
- build
- dev
- import
- normal
changed_files:
- src/rust/game/forge-game-engine/src/lib.rs
changed_modules:
- crate:forge-game-engine
commands:
- argv:
  - cargo
  - test
  - --manifest-path
  - /workspace/homelab/src/rust/applications/Cargo.toml
  - --offline
  - --locked
  - -p
  - forge-game-scout
  kind: cargo
- argv:
  - cargo
  - test
  - --manifest-path
  - /workspace/homelab/src/rust/game/Cargo.toml
  - --offline
  - --locked
  - -p
  - forge-game-engine
  - -p
  - forge-playtest-web
  kind: cargo
conservative_invalidation: false
deleted_modules: []
direct_dependents:
- crate:forge-game-scout
- crate:forge-playtest-web
format_version: 1
incomplete_graph: false
selected_rust_crates:
- forge-game-engine
- forge-game-scout
- forge-playtest-web
`;
  const parsed = parseSimpleYaml(sample);
  assert.equal(parsed.format_version, 1);
  assert.equal(parsed.incomplete_graph, false);
  assert.equal(parsed.conservative_invalidation, false);
  assert.deepEqual(parsed.deleted_modules, []);
  assert.deepEqual(parsed.selected_rust_crates, [
    'forge-game-engine',
    'forge-game-scout',
    'forge-playtest-web',
  ]);
  const groups = extractCargoGroupsFromPlan(parsed);
  assert.deepEqual(groups, [
    {
      manifest: '/workspace/homelab/src/rust/applications/Cargo.toml',
      packages: ['forge-game-scout'],
    },
    {
      manifest: '/workspace/homelab/src/rust/game/Cargo.toml',
      packages: ['forge-game-engine', 'forge-playtest-web'],
    },
  ]);
});

test('union ORs hits across peers and reconciles file/crate/workspace/grand totals', () => {
  const inv = new Map([
    ['forge-core', { workspace: 'kernel', relDir: 'src/rust/kernel/forge-core' }],
    ['forge-scene', { workspace: 'authoring', relDir: 'src/rust/authoring/forge-scene' }],
  ]);
  const peer1 = new Map([
    [
      'src/rust/kernel/forge-core/src/lib.rs',
      new Map([
        [1, true],
        [2, false],
        [3, false],
        [4, true],
      ]),
    ],
  ]);
  const peer2 = new Map([
    [
      'src/rust/kernel/forge-core/src/lib.rs',
      new Map([
        [1, false],
        [2, true],
        [3, false],
        [4, true],
      ]),
    ],
    [
      'src/rust/authoring/forge-scene/src/lib.rs',
      new Map([
        [10, true],
        [11, false],
      ]),
    ],
  ]);
  const res = unionAndReconcile([peer1, peer2], inv);
  assert.equal(res.reconciled, true);
  assert.equal(res.totals.covered, 4);
  assert.equal(res.totals.total, 6);
  assert.equal(res.totals.uncovered, 2);
  assert.equal(res.totals.lines_short_of_85pct, 2);
  assert.equal(res.totals.meets_strict_85, false);
});

test('strict 85% boundary matches exclusive >85% policy', () => {
  assert.equal(strict85Shortfall(85, 100), 1);
  assert.equal(strict85Shortfall(86, 100), 0);
  assert.equal(strict85Shortfall(85000, 100000), 1);
  assert.equal(strict85Shortfall(85001, 100000), 0);
});

test('buildPeerIgnore expands compile_registry and all source_root placeholders', () => {
  const regex = buildPeerIgnore('/workspace/homelab', '/workspace/coverage/cargo');
  assert.equal(regex.includes('{compile_registry}'), false);
  assert.equal(regex.includes('{source_root}'), false);
  const re = new RegExp(regex);
  assert.equal(re.test('/workspace/coverage/cargo/registry/src/foo.rs'), true);
  assert.equal(re.test('/workspace/homelab/src/rust/kernel/forge-core/tests/foo.rs'), true);
  assert.equal(re.test('/workspace/homelab/src/rust/runtime/forge-work/src/foo_tests.rs'), true);
  assert.equal(re.test('/workspace/homelab/src/rust/runtime/forge-work/src/tests.rs'), true);
  assert.equal(re.test('/workspace/homelab/src/rust/runtime/forge-work/src/lib.rs'), false);
});

test('parses libtest totals, runtime PG16 skips, ignored cases, and FORGE_BDD receipts', () => {
  const log = `
     Running tests/bdd_dog.rs (/tmp/deps/bdd_dog-123)
running 2 tests
test dog_feature ... FORGE_BDD {"assertions":["a stranger can read its owner's name"],"feature":"A dog","line":9,"scenario":"A stranger reads the collar","test":"dog_feature"}
ok
test pg_only_case ... ignored, protected main requires disposable PostgreSQL 16
test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s
     Running tests/sdlc_telemetry_pg16.rs (/tmp/deps/sdlc-456)
running 1 test
SKIP cli_and_mcp (forge-scene/tests/sdlc_telemetry_pg16.rs:34:9): disposable PostgreSQL 16 is unavailable
test cli_and_mcp ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
`;
  const ws = parseWorkspaceTestLog('authoring', log, 'authoring.log');
  assert.equal(ws.targets_executed, 2);
  assert.equal(ws.libtest_passed, 2);
  assert.equal(ws.effective_passed, 1);
  assert.equal(ws.libtest_failed, 0);
  assert.equal(ws.libtest_ignored, 1);
  assert.equal(ws.runtime_skip_events, 1);
  assert.equal(ws.runtime_skipped_tests.length, 1);
  assert.equal(ws.receipts.length, 1);
  assert.equal(ws.receipts[0].test_name, 'bdd_dog::dog_feature');
  assert.equal(ws.receipts[0].scenario, 'A stranger reads the collar');

  const scenarios = [
    {
      feature_path: 'src/rust/authoring/forge-scene/features/dog.feature',
      owning_crate: 'forge-scene',
      feature_heading: 'A dog',
      scenario: 'A stranger reads the collar',
      line: 9,
    },
    {
      feature_path: 'src/rust/authoring/forge-scene/features/dog.feature',
      owning_crate: 'forge-scene',
      feature_heading: 'A dog',
      scenario: 'Unbound scenario',
      line: 20,
    },
  ];
  const { rows, summary, unboundFeatureRows } = buildScenarioLedger({
    scenarios,
    staticBindings: new Map([
      [
        'src/rust/authoring/forge-scene/features/dog.feature',
        ['src/rust/authoring/forge-scene/tests/bdd_dog.rs'],
      ],
    ]),
    receipts: ws.receipts,
    passedCases: ws.passed_cases,
    verifiedCommit: 'deadbeef'.repeat(5),
    verifiedAtUtc: '2026-12-14T00:00:00Z',
  });
  assert.equal(summary.total_scenarios, 2);
  assert.equal(summary.bound_typed_receipt, 1);
  assert.equal(summary.unbound_total, 1);
  assert.equal(summary.unbound_static_binding_unexecuted, 1);
  assert.equal(unboundFeatureRows.length, 1);
  assert.equal(unboundFeatureRows[0].unbound_scenarios, 1);
  assert.equal(rows[0].binding_status, 'bound_typed_receipt');
  assert.equal(rows[1].binding_status, 'unbound_static_binding_unexecuted');
});

test('validates peer summary.json and lines.lcov identically to forge-ci', () => {
  const td = fs.mkdtempSync(path.join(os.tmpdir(), 'q17-cov-test-'));
  try {
    const manifest = path.join(td, 'src', 'rust', 'kernel', 'Cargo.toml');
    fs.mkdirSync(path.dirname(manifest), { recursive: true });
    fs.writeFileSync(manifest, '[workspace]\n', 'utf8');
    const resolvedManifest = fs.realpathSync(manifest);
    const fAbs = path.join(fs.realpathSync(td), 'src', 'rust', 'kernel', 'forge-core', 'src', 'lib.rs');
    const summary = {
      type: 'llvm.coverage.json.export',
      cargo_llvm_cov: { version: '0.9.2', manifest_path: resolvedManifest },
      data: [
        {
          files: [{ filename: fAbs, summary: { lines: { covered: 2, count: 3 } } }],
          totals: { lines: { covered: 2, count: 3 } },
        },
      ],
    };
    const lcov = `SF:${fAbs}\nDA:1,1\nDA:2,0\nDA:3,5\nLF:3\nLH:2\nend_of_record\n`;
    const { parsed, stats } = parseAndValidatePeerCoverage({
      wsName: 'kernel',
      manifestPath: manifest,
      summaryText: JSON.stringify(summary),
      lcovText: lcov,
      repoRoot: td,
      trackedRustFiles: new Set(['src/rust/kernel/forge-core/src/lib.rs']),
    });
    assert.equal(stats.llvm_json_covered, 2);
    assert.equal(stats.llvm_json_total, 3);
    assert.deepEqual(
      [...parsed.get('src/rust/kernel/forge-core/src/lib.rs').entries()],
      [
        [1, true],
        [2, false],
        [3, true],
      ],
    );
  } finally {
    fs.rmSync(td, { recursive: true, force: true });
  }
});

test('detects duplicate Running targets and failing test cases in workspace logs', () => {
  const log = `
     Running tests/dup_suite.rs (/tmp/deps/dup_suite-abc)
running 2 tests
test alpha ... ok
test beta ... FAILED
test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
     Running tests/dup_suite.rs (/tmp/deps/dup_suite-abc)
running 1 test
test alpha ... ok
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
`;
  const ws = parseWorkspaceTestLog('authoring', log, 'authoring.log');
  assert.equal(ws.libtest_failed, 1);
  assert.deepEqual(ws.failed_cases, ['dup_suite::beta']);
  assert.equal(ws.duplicate_targets.length, 1);
});

test('recovers FORGE_BDD JSON interleaved with libtest stdout across lines and flags unrecoverable lines', () => {
  const log = `
     Running tests/bdd_saga_owner_recovery.rs (/tmp/deps/bdd_saga_owner_recovery-123)
running 2 tests
FORGE_BDD {"assertionstest owner_control::first ... ok"
:["first assertion"],"feature":"Owner reverification","line":8,"scenario":"Reverify","test":"owner_control::second"}
test owner_control::second ... ok
FORGE_BDD {"broken_json_no_closing
test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
`;
  const ws = parseWorkspaceTestLog('authoring', log, 'authoring.log');
  assert.equal(ws.receipts.length, 1);
  assert.equal(ws.receipts[0].scenario, 'Reverify');
  assert.deepEqual(ws.receipts[0].assertions, ['first assertion']);
  assert.equal(ws.passed_cases.has('bdd_saga_owner_recovery::owner_control::first'), true);
  assert.equal(ws.passed_cases.has('bdd_saga_owner_recovery::owner_control::second'), true);
  assert.equal(ws.malformed_receipts.length, 1);
});
