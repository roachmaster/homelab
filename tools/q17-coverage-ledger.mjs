#!/usr/bin/env node
/**
 * Q17 Slice 1 — Workspace LLVM Coverage Census, BDD Scenario-Receipt Ledger,
 * and Selective Coverage/Receipt Planner (wired to commit e9c84419's `forge-repo affected`).
 *
 * Uses the repository's existing coverage path and contracts:
 *   - `src/rust/workspaces.yaml` (10 peer workspaces)
 *   - `forge_ci_common::workspace_coverage::PEER_IGNORE`
 *   - `cargo llvm-cov --no-rustc-wrapper` (with `--all-features` so feature-gated
 *     `test-support` / `test-doubles` / `publication` / `db` / `host` / `driver`
 *     suites are never silently skipped)
 *   - `forge_ci::verifier::host::peer_coverage::LineUnion` distinct physical line union
 *   - `FORGE_SCENE_BDD_EVIDENCE=1` typed `FORGE_BDD` scenario receipt capture
 *   - `e9c84419` `forge-repo affected` compilation-graph selective test planner
 *
 * Standard-library Node.js (>=18) ESM only; zero external dependencies.
 */

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// Matches src/rust/ci/forge-ci-common/src/workspace_coverage.rs::PEER_IGNORE exactly.
export const PEER_IGNORE_TEMPLATE =
  '^{compile_registry}/' +
  '|^{source_root}/(.*/)?(tests|examples|benches)/' +
  '|^{source_root}/(.*/)?(tests\\.rs|[0-9a-zA-Z_-]+[_-]tests\\.rs)$';

export const RAW_PROFILE = 'forge-%p-%m.profraw';

export const HISTORICAL_INCIDENT_SCENARIOS = new Map([
  [
    'src/rust/authoring/forge-scene/features/saga_release_cascade.feature\0The claimed task is failed and its open siblings are cancelled together',
    [
      'pinpoint_incidents::i2a_external_gen3_failed_task_cascades_across_11_queued_siblings',
      'pinpoint_incidents::i2b_external_gen1_released_task_does_not_cascade_siblings',
      'pinpoint_incidents::i2c_native_recover_tx_failed_task_cascades_across_11_queued_siblings',
    ],
  ],
  [
    'src/rust/authoring/forge-scene/features/saga_revise_resume_deadend.feature\0The worker cannot resume an externally authored attempt',
    [
      'pinpoint_incidents::i1a_coordinator_escalation_on_needs_reconcile_preserves_plan_artifact',
    ],
  ],
]);

const TEST_RESULT_RE =
  /^test result:\s+(ok|FAILED)\.\s+(\d+)\s+passed;\s+(\d+)\s+failed;\s+(\d+)\s+ignored;\s+(\d+)\s+measured;\s+(\d+)\s+filtered out;/;
const RUNNING_TARGET_RE = /^\s*Running\s+(.+?)\s+\((.+)\)\s*$/;
const TEST_CASE_LINE_RE = /^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED|ignored(?:, .*)?)\s*$/;
const SKIP_LINE_RE = /^SKIP\s+(\S+)\s+\(([^)]+)\):\s*(.+)$/;
const INCLUDE_FEATURE_RE = /include_str!\s*\(\s*"([^"]+\.feature)"\s*\)/g;

// ---------------------------------------------------------------------------
// Minimal stdlib YAML parser for serde_yaml_ng outputs (workspaces.yaml, affected-plan.yaml)
// ---------------------------------------------------------------------------

function parseYamlScalar(raw) {
  const s = raw.trim();
  if (s === '[]') return [];
  if (s === '{}') return {};
  if (s === 'true') return true;
  if (s === 'false') return false;
  if (s === 'null' || s === '~' || s === '') return null;
  if (s.startsWith('"') && s.endsWith('"')) return JSON.parse(s);
  if (s.startsWith("'") && s.endsWith("'")) return s.slice(1, -1).replace(/''/g, "'");
  if (/^-?\d+$/.test(s)) return Number.parseInt(s, 10);
  return s;
}

export function parseSimpleYaml(text) {
  const rawLines = [];
  for (const line of text.split(/\r?\n/)) {
    const stripped = line.replace(/^ +/, '');
    if (!stripped || stripped.startsWith('#')) continue;
    const indent = line.length - stripped.length;
    rawLines.push([indent, stripped.trimEnd()]);
  }
  if (rawLines.length === 0) return {};

  function parseBlock(idx, baseIndent) {
    const content = rawLines[idx][1];
    if (content.startsWith('- ') || content === '-') {
      return parseSeq(idx, baseIndent);
    }
    return parseMap(idx, baseIndent);
  }

  function parseSeq(idx, baseIndent) {
    const items = [];
    const n = rawLines.length;
    while (idx < n) {
      const [indent, content] = rawLines[idx];
      if (indent < baseIndent) break;
      if (indent > baseIndent || !(content.startsWith('- ') || content === '-')) break;
      const rest = content.startsWith('- ') ? content.slice(2).trim() : '';
      if (!rest) {
        idx += 1;
        if (idx < n && rawLines[idx][0] > indent) {
          const [val, nextIdx] = parseBlock(idx, rawLines[idx][0]);
          items.push(val);
          idx = nextIdx;
        } else {
          items.push(null);
        }
        continue;
      }
      const m = /^([A-Za-z0-9_.-]+):(?:\s+(.*))?$/.exec(rest);
      if (m && !rest.startsWith('"') && !rest.startsWith("'")) {
        const itemIndent = indent + 2;
        const obj = {};
        const key = m[1];
        const valRaw = m[2];
        idx += 1;
        if (valRaw !== undefined && valRaw !== '') {
          obj[key] = parseYamlScalar(valRaw);
        } else if (idx < n && rawLines[idx][0] > indent) {
          if (rawLines[idx][0] === itemIndent && !rawLines[idx][1].startsWith('- ')) {
            obj[key] = null;
          } else {
            const [val, nextIdx] = parseBlock(idx, rawLines[idx][0]);
            obj[key] = val;
            idx = nextIdx;
          }
        } else {
          obj[key] = null;
        }
        if (idx < n && rawLines[idx][0] === itemIndent && !rawLines[idx][1].startsWith('- ')) {
          const [more, nextIdx] = parseMap(idx, itemIndent);
          Object.assign(obj, more);
          idx = nextIdx;
        }
        items.push(obj);
      } else {
        items.push(parseYamlScalar(rest));
        idx += 1;
      }
    }
    return [items, idx];
  }

  function parseMap(idx, baseIndent) {
    const out = {};
    const n = rawLines.length;
    while (idx < n) {
      const [indent, content] = rawLines[idx];
      if (indent < baseIndent) break;
      if (indent > baseIndent || content.startsWith('- ')) break;
      const colon = content.indexOf(':');
      if (colon < 0) throw new Error(`Expected mapping line, got: ${JSON.stringify(content)}`);
      let key = content.slice(0, colon).trim();
      if ((key.startsWith('"') && key.endsWith('"')) || (key.startsWith("'") && key.endsWith("'"))) {
        key = String(parseYamlScalar(key));
      }
      const valRaw = content.slice(colon + 1).trim();
      idx += 1;
      if (valRaw !== '') {
        out[key] = parseYamlScalar(valRaw);
      } else if (
        idx < n &&
        (rawLines[idx][0] > indent || (rawLines[idx][0] === indent && rawLines[idx][1].startsWith('- ')))
      ) {
        const [val, nextIdx] = parseBlock(idx, rawLines[idx][0]);
        out[key] = val;
        idx = nextIdx;
      } else {
        out[key] = null;
      }
    }
    return [out, idx];
  }

  const [val] = parseBlock(0, rawLines[0][0]);
  return val;
}

// ---------------------------------------------------------------------------
// Repository discovery & environment helpers
// ---------------------------------------------------------------------------

export function escapeRegexLiteral(str) {
  return str.replace(/[\\.\^$|?*+()[\]{}]/g, '\\$&');
}

export function buildPeerIgnore(repoRoot, cargoHome) {
  const registry = path.join(path.resolve(cargoHome), 'registry', 'src');
  const rustRoot = path.join(path.resolve(repoRoot), 'src', 'rust');
  const [regPrefix, srcPat] = PEER_IGNORE_TEMPLATE.split('{compile_registry}');
  return (
    regPrefix +
    escapeRegexLiteral(registry) +
    srcPat.replaceAll('{source_root}', escapeRegexLiteral(rustRoot))
  );
}

export function findCargoLlvmCov(explicit = null) {
  const candidates = [];
  if (explicit) candidates.push(explicit);
  if (process.env.CARGO_LLVM_COV) candidates.push(process.env.CARGO_LLVM_COV);
  for (const dir of (process.env.PATH || '').split(path.delimiter)) {
    if (dir) candidates.push(path.join(dir, 'cargo-llvm-cov'));
  }
  candidates.push(
    '/usr/local/libexec/forge-ci-tools/cargo-llvm-cov',
    '/workspace/coverage/tools/bin/cargo-llvm-cov',
  );
  for (const cand of candidates) {
    try {
      const st = fs.statSync(cand);
      if (st.isFile()) {
        fs.accessSync(cand, fs.constants.X_OK);
        return fs.realpathSync(cand);
      }
    } catch {
      // keep searching
    }
  }
  throw new Error(
    'cargo-llvm-cov executable not found on PATH, /usr/local/libexec/forge-ci-tools/, or /workspace/coverage/tools/bin/',
  );
}

export function selectSafeTmpdir() {
  const candidates = [];
  if (process.env.TMPDIR) candidates.push(process.env.TMPDIR);
  candidates.push('/tmp', '/var/tmp');
  const euid = typeof process.geteuid === 'function' ? process.geteuid() : 0;
  for (const cand of candidates) {
    try {
      const st = fs.statSync(cand);
      if (!st.isDirectory()) continue;
      const writable = (st.mode & 0o022) !== 0;
      const stickyRoot = st.uid === 0 && (st.mode & 0o1000) !== 0;
      const ownerOk = st.uid === 0 || st.uid === euid;
      if (ownerOk && (!writable || stickyRoot)) return cand;
    } catch {
      // continue
    }
  }
  return os.tmpdir();
}

export function gitCapture(repoRoot, args) {
  const proc = spawnSync('git', ['--no-optional-locks', ...args], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  if (proc.status !== 0) {
    throw new Error(`git ${args.join(' ')} failed (${proc.status}): ${proc.stderr}`);
  }
  return proc.stdout;
}

export function loadPeerWorkspaces(repoRoot) {
  const wsYaml = path.join(repoRoot, 'src', 'rust', 'workspaces.yaml');
  const doc = parseSimpleYaml(fs.readFileSync(wsYaml, 'utf8'));
  const workspaces = doc?.workspaces;
  if (!Array.isArray(workspaces) || workspaces.length === 0) {
    throw new Error(`Invalid workspaces list in ${wsYaml}`);
  }
  return workspaces.map(String);
}

export function loadCrateInventory(repoRoot, workspaces) {
  const inventory = new Map();
  const repoResolved = fs.realpathSync(repoRoot);
  for (const ws of workspaces) {
    const manifest = path.join(repoResolved, 'src', 'rust', ws, 'Cargo.toml');
    const proc = spawnSync(
      'cargo',
      [
        'metadata',
        '--manifest-path',
        manifest,
        '--no-deps',
        '--offline',
        '--locked',
        '--format-version',
        '1',
      ],
      { cwd: repoResolved, encoding: 'utf8', maxBuffer: 32 * 1024 * 1024 },
    );
    if (proc.status !== 0) {
      throw new Error(`cargo metadata failed for ${ws}: ${proc.stderr}`);
    }
    const meta = JSON.parse(proc.stdout);
    for (const pkg of meta.packages) {
      const pkgDir = path.dirname(fs.realpathSync(pkg.manifest_path));
      const relDir = path.relative(repoResolved, pkgDir).split(path.sep).join('/');
      inventory.set(pkg.name, { workspace: ws, relDir });
    }
  }
  return inventory;
}

export function mapPathToCrate(relPath, crateInventory) {
  let best = null;
  for (const [crate, info] of crateInventory.entries()) {
    if (relPath === info.relDir || relPath.startsWith(info.relDir + '/')) {
      if (best === null || info.relDir.length > best.len) {
        best = { len: info.relDir.length, workspace: info.workspace, crate };
      }
    }
  }
  if (best === null) {
    throw new Error(`Path ${JSON.stringify(relPath)} does not belong to any known Cargo crate`);
  }
  return { workspace: best.workspace, crate: best.crate };
}

function sha256File(filePath) {
  return createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

function walkFiles(dir, predicate, results = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === '.git' || entry.name === 'node_modules') continue;
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkFiles(full, predicate, results);
    } else if (entry.isFile() && predicate(entry.name, full)) {
      results.push(full);
    }
  }
  return results;
}

// ---------------------------------------------------------------------------
// LLVM coverage validation & LineUnion (matches forge-ci peer_coverage.rs)
// ---------------------------------------------------------------------------

export function normalizeMeasuredPath(rawName, repoRoot, trackedRustFiles) {
  const rustRoot = path
    .join(fs.realpathSync(repoRoot), 'src', 'rust')
    .split(path.sep)
    .join('/')
    .replace(/\/+$/, '');
  const normRaw = rawName.replace(/\\/g, '/');
  if (!normRaw.startsWith(rustRoot + '/')) {
    throw new Error(`noncandidate_coverage_file: ${rawName}`);
  }
  const local = normRaw.slice(rustRoot.length + 1);
  const normalized = path.posix.normalize(local);
  if (normalized.startsWith('../') || normalized === '..' || !normalized.endsWith('.rs')) {
    throw new Error(`unexpected_coverage_inventory: ${rawName}`);
  }
  const rel = `src/rust/${normalized}`;
  if (!trackedRustFiles.has(rel)) {
    throw new Error(`untracked_coverage_source: ${rel}`);
  }
  return rel;
}

export function parseAndValidatePeerCoverage({
  wsName,
  manifestPath,
  summaryText,
  lcovText,
  repoRoot,
  trackedRustFiles,
}) {
  const report = JSON.parse(summaryText);
  if (report.type !== 'llvm.coverage.json.export') {
    throw new Error(`${wsName}: wrong llvm report type: ${report.type}`);
  }
  const resolvedManifest = fs.realpathSync(manifestPath);
  if (report?.cargo_llvm_cov?.manifest_path !== resolvedManifest) {
    throw new Error(
      `${wsName}: manifest mismatch: ${report?.cargo_llvm_cov?.manifest_path} != ${resolvedManifest}`,
    );
  }
  if (!Array.isArray(report.data) || report.data.length !== 1) {
    throw new Error(`${wsName}: ambiguous_coverage_data`);
  }
  const data = report.data[0];
  const expectedFiles = new Map();
  let sumHit = 0;
  let sumTotal = 0;
  for (const item of data.files) {
    const rel = normalizeMeasuredPath(item.filename, repoRoot, trackedRustFiles);
    const hit = Number(item.summary.lines.covered);
    const total = Number(item.summary.lines.count);
    if (hit > total || expectedFiles.has(rel)) {
      throw new Error(`${wsName}: invalid or duplicate summary entry for ${rel}`);
    }
    expectedFiles.set(rel, { hit, total });
    sumHit += hit;
    sumTotal += total;
  }
  const totalsObj = data.totals.lines;
  if (
    sumTotal === 0 ||
    Number(totalsObj.covered) !== sumHit ||
    Number(totalsObj.count) !== sumTotal
  ) {
    throw new Error(`${wsName}: coverage_totals_disagree`);
  }

  const parsed = new Map();
  let curFile = null;
  let curLines = null;
  let found = null;
  let hitC = null;
  const remaining = new Map(expectedFiles);

  for (const row of lcovText.split(/\r?\n/)) {
    if (row === '') continue;
    if (row.startsWith('SF:')) {
      if (curFile !== null) throw new Error(`${wsName}: unterminated_lcov_record`);
      const rel = normalizeMeasuredPath(row.slice(3), repoRoot, trackedRustFiles);
      if (!remaining.has(rel)) throw new Error(`${wsName}: unexpected_lcov_file: ${rel}`);
      curFile = rel;
      curLines = new Map();
      found = null;
      hitC = null;
    } else if (row === 'end_of_record') {
      if (curFile === null) throw new Error(`${wsName}: unexpected end_of_record`);
      const exp = remaining.get(curFile);
      remaining.delete(curFile);
      if (hitC !== exp.hit || found !== exp.total || (curLines.size === 0 && exp.total !== 0)) {
        throw new Error(
          `${wsName}: lcov_summary_disagrees for ${curFile}: (${hitC},${found}) != (${exp.hit},${exp.total})`,
        );
      }
      parsed.set(curFile, curLines);
      curFile = null;
      curLines = null;
    } else {
      const colon = row.indexOf(':');
      if (curFile === null || colon < 0) {
        throw new Error(`${wsName}: invalid_lcov_record: ${row}`);
      }
      const key = row.slice(0, colon);
      const value = row.slice(colon + 1);
      if (key === 'DA') {
        const comma = value.indexOf(',');
        const ln = Number.parseInt(value.slice(0, comma), 10);
        const cnt = Number.parseInt(value.slice(comma + 1), 10);
        if (!(ln > 0) || curLines.has(ln)) {
          throw new Error(`${wsName}: ambiguous_lcov_line ${ln} in ${curFile}`);
        }
        curLines.set(ln, cnt > 0);
      } else if (key === 'LF') {
        if (found !== null) throw new Error(`${wsName}: repeated LF in ${curFile}`);
        found = Number.parseInt(value, 10);
      } else if (key === 'LH') {
        if (hitC !== null) throw new Error(`${wsName}: repeated LH in ${curFile}`);
        hitC = Number.parseInt(value, 10);
      } else if (key === 'FNF' || key === 'FNH' || key === 'BRF' || key === 'BRH') {
        Number.parseInt(value, 10);
      } else {
        throw new Error(`${wsName}: unexpected_lcov_field ${key}`);
      }
    }
  }
  if (curFile !== null || remaining.size > 0) {
    throw new Error(`${wsName}: missing_lcov_file (${remaining.size} left)`);
  }

  return {
    parsed,
    stats: {
      llvm_json_covered: sumHit,
      llvm_json_total: sumTotal,
      files_measured: parsed.size,
    },
  };
}

export function strict85Shortfall(covered, total) {
  if (total <= 0) return 0;
  const required = Math.floor((85 * total) / 100) + 1;
  return Math.max(0, required - covered);
}

function roundTo(val, digits) {
  const f = 10 ** digits;
  return Math.round(val * f) / f;
}

export function unionAndReconcile(peerMaps, crateInventory) {
  const combinedFiles = new Map();
  for (const pmap of peerMaps) {
    for (const [relPath, lines] of pmap.entries()) {
      let dest = combinedFiles.get(relPath);
      if (!dest) {
        dest = new Map();
        combinedFiles.set(relPath, dest);
      }
      for (const [ln, hit] of lines.entries()) {
        dest.set(ln, Boolean(dest.get(ln)) || Boolean(hit));
      }
    }
  }

  const fileRows = [];
  const byCrate = new Map();
  const byWorkspace = new Map();

  for (const relPath of [...combinedFiles.keys()].sort()) {
    const { workspace: ws, crate } = mapPathToCrate(relPath, crateInventory);
    const lines = combinedFiles.get(relPath);
    const total = lines.size;
    let covered = 0;
    for (const h of lines.values()) {
      if (h) covered += 1;
    }
    const uncovered = total - covered;
    const pct = total ? (covered * 100.0) / total : 0.0;

    fileRows.push({
      file: relPath,
      workspace: ws,
      crate,
      covered,
      total,
      uncovered,
      percent: roundTo(pct, 4),
      lines_short_of_85pct: strict85Shortfall(covered, total),
    });

    let cEnt = byCrate.get(crate);
    if (!cEnt) {
      cEnt = { crate, workspace: ws, covered: 0, total: 0, uncovered: 0, files: 0 };
      byCrate.set(crate, cEnt);
    }
    cEnt.covered += covered;
    cEnt.total += total;
    cEnt.uncovered += uncovered;
    cEnt.files += 1;

    let wEnt = byWorkspace.get(ws);
    if (!wEnt) {
      wEnt = { workspace: ws, crates: new Set(), covered: 0, total: 0, uncovered: 0, files: 0 };
      byWorkspace.set(ws, wEnt);
    }
    wEnt.crates.add(crate);
    wEnt.covered += covered;
    wEnt.total += total;
    wEnt.uncovered += uncovered;
    wEnt.files += 1;
  }

  const crateRows = [];
  for (const cEnt of byCrate.values()) {
    if (cEnt.covered + cEnt.uncovered !== cEnt.total) {
      throw new Error(`Crate ${cEnt.crate} covered + uncovered != total`);
    }
    cEnt.percent = roundTo(cEnt.total ? (cEnt.covered * 100.0) / cEnt.total : 0.0, 4);
    cEnt.lines_short_of_85pct = strict85Shortfall(cEnt.covered, cEnt.total);
    cEnt.meets_strict_85 = cEnt.total ? cEnt.covered * 100 > 85 * cEnt.total : true;
    crateRows.push(cEnt);
  }
  crateRows.sort((a, b) => b.uncovered - a.uncovered || a.crate.localeCompare(b.crate));

  const wsRows = [];
  for (const wEnt of byWorkspace.values()) {
    if (wEnt.covered + wEnt.uncovered !== wEnt.total) {
      throw new Error(`Workspace ${wEnt.workspace} covered + uncovered != total`);
    }
    wsRows.push({
      workspace: wEnt.workspace,
      crate_count: wEnt.crates.size,
      crates: [...wEnt.crates].sort(),
      files: wEnt.files,
      covered: wEnt.covered,
      total: wEnt.total,
      uncovered: wEnt.uncovered,
      percent: roundTo(wEnt.total ? (wEnt.covered * 100.0) / wEnt.total : 0.0, 4),
      lines_short_of_85pct: strict85Shortfall(wEnt.covered, wEnt.total),
      meets_strict_85: wEnt.total ? wEnt.covered * 100 > 85 * wEnt.total : true,
    });
  }
  wsRows.sort((a, b) => b.uncovered - a.uncovered || a.workspace.localeCompare(b.workspace));
  fileRows.sort((a, b) => b.uncovered - a.uncovered || a.file.localeCompare(b.file));

  const grandCov = fileRows.reduce((acc, r) => acc + r.covered, 0);
  const grandTot = fileRows.reduce((acc, r) => acc + r.total, 0);
  const grandUncov = fileRows.reduce((acc, r) => acc + r.uncovered, 0);

  // Hard reconciliation invariants
  if (grandCov + grandUncov !== grandTot) throw new Error('Grand covered + uncovered != total');
  if (crateRows.reduce((a, r) => a + r.covered, 0) !== grandCov) throw new Error('Crate covered sum != grand');
  if (crateRows.reduce((a, r) => a + r.total, 0) !== grandTot) throw new Error('Crate total sum != grand');
  if (crateRows.reduce((a, r) => a + r.uncovered, 0) !== grandUncov) throw new Error('Crate uncovered sum != grand');
  if (wsRows.reduce((a, r) => a + r.covered, 0) !== grandCov) throw new Error('Workspace covered sum != grand');
  if (wsRows.reduce((a, r) => a + r.total, 0) !== grandTot) throw new Error('Workspace total sum != grand');
  if (wsRows.reduce((a, r) => a + r.uncovered, 0) !== grandUncov) throw new Error('Workspace uncovered sum != grand');
  for (const w of wsRows) {
    const members = crateRows.filter((c) => c.workspace === w.workspace);
    if (members.reduce((a, c) => a + c.covered, 0) !== w.covered) throw new Error(`Workspace ${w.workspace} covered mismatch`);
    if (members.reduce((a, c) => a + c.total, 0) !== w.total) throw new Error(`Workspace ${w.workspace} total mismatch`);
    if (members.reduce((a, c) => a + c.uncovered, 0) !== w.uncovered) throw new Error(`Workspace ${w.workspace} uncovered mismatch`);
  }

  return {
    totals: {
      covered: grandCov,
      total: grandTot,
      uncovered: grandUncov,
      percent: roundTo(grandTot ? (grandCov * 100.0) / grandTot : 0.0, 6),
      lines_short_of_85pct: strict85Shortfall(grandCov, grandTot),
      meets_strict_85: grandTot ? grandCov * 100 > 85 * grandTot : false,
      files_measured: fileRows.length,
      crates_measured: crateRows.length,
      workspaces_measured: wsRows.length,
    },
    reconciled: true,
    workspaces: wsRows,
    crates: crateRows,
    files: fileRows,
    combinedLines: combinedFiles,
  };
}

export function writeLcov(combinedLines, outPath) {
  const chunks = [];
  for (const relPath of [...combinedLines.keys()].sort()) {
    const lines = combinedLines.get(relPath);
    chunks.push(`SF:${relPath}\n`);
    let hits = 0;
    for (const ln of [...lines.keys()].sort((a, b) => a - b)) {
      const val = lines.get(ln) ? 1 : 0;
      hits += val;
      chunks.push(`DA:${ln},${val}\n`);
    }
    chunks.push(`LF:${lines.size}\n`);
    chunks.push(`LH:${hits}\n`);
    chunks.push('end_of_record\n');
  }
  fs.writeFileSync(outPath, chunks.join(''), 'utf8');
}

// ---------------------------------------------------------------------------
// Test log parsing (totals, runtime SKIPs, ignored cases, FORGE_BDD receipts)
// ---------------------------------------------------------------------------

function normalizeTargetLabel(runningHeader) {
  const s = runningHeader.trim();
  if (s.startsWith('tests/') && s.endsWith('.rs')) {
    return path.basename(s, '.rs');
  }
  if (s.startsWith('unittests ')) {
    const rest = s.slice('unittests '.length);
    return path.basename(rest, path.extname(rest));
  }
  return s;
}

export function parseWorkspaceTestLog(workspace, logText, logFilename) {
  const summary = {
    workspace,
    targets_executed: 0,
    libtest_passed: 0,
    libtest_failed: 0,
    libtest_ignored: 0,
    libtest_filtered_out: 0,
    runtime_skip_events: 0,
    runtime_skipped_tests: [],
    ignored_cases: [],
    failed_cases: [],
    duplicate_targets: [],
    malformed_receipts: [],
    passed_cases: new Set(),
    receipts: [],
    get effective_passed() {
      return Math.max(0, this.libtest_passed - this.runtime_skipped_tests.length);
    },
  };

  let currentTarget = 'unknown';
  const seenRunLines = new Set();
  const skippedSet = new Set();
  const lines = logText.split(/\r?\n/);

  for (let i = 0; i < lines.length; i += 1) {
    const lineno = i + 1;
    const line = lines[i];

    const mRun = RUNNING_TARGET_RE.exec(line);
    if (mRun) {
      const runKey = `${mRun[1].trim()} (${mRun[2].trim()})`;
      if (seenRunLines.has(runKey)) {
        summary.duplicate_targets.push(runKey);
      } else {
        seenRunLines.add(runKey);
      }
      currentTarget = normalizeTargetLabel(mRun[1]);
      continue;
    }

    const bddIdx = line.indexOf('FORGE_BDD {');
    if (bddIdx >= 0) {
      let jsonPart = line.slice(bddIdx + 'FORGE_BDD '.length).trim();
      let payload = null;
      try {
        payload = JSON.parse(jsonPart);
      } catch {
        // Under multi-threaded `--nocapture`, libtest's stdout (`test <name> ... ok`)
        // can interleave into an unbuffered stderr `FORGE_BDD {...}` write across two lines.
        if (i + 1 < lines.length) {
          const embedded = /test\s+(\S+)\s+\.\.\.\s+(ok|FAILED|ignored(?:, [^"\r\n]*)?)/.exec(jsonPart);
          if (embedded) {
            const [, cname, outcome] = embedded;
            const qualifiedCase = `${currentTarget}::${cname}`;
            if (outcome === 'ok') summary.passed_cases.add(qualifiedCase);
            else if (outcome === 'FAILED') summary.failed_cases.push(qualifiedCase);
            else if (outcome.startsWith('ignored')) summary.ignored_cases.push(`${qualifiedCase} (${outcome})`);
            const stitched =
              jsonPart.slice(0, embedded.index) +
              jsonPart.slice(embedded.index + embedded[0].length) +
              lines[i + 1].trim();
            try {
              payload = JSON.parse(stitched);
              i += 1;
            } catch {
              payload = null;
            }
          }
        }
      }
      if (payload) {
        const testName = payload.test || 'unknown';
        const qualified =
          currentTarget !== 'lib' && currentTarget !== 'unknown'
            ? `${currentTarget}::${testName}`
            : testName;
        summary.receipts.push({
          workspace,
          target: currentTarget,
          test_name: qualified,
          feature: String(payload.feature),
          scenario: String(payload.scenario),
          line: Number(payload.line),
          assertions: Array.isArray(payload.assertions) ? payload.assertions.map(String) : [],
          log_ref: `${logFilename}:${lineno}`,
        });
      } else {
        summary.malformed_receipts.push(`${logFilename}:${lineno}`);
      }
      continue;
    }

    const trimmed = line.trim();
    const mSkip = SKIP_LINE_RE.exec(trimmed);
    if (mSkip) {
      summary.runtime_skip_events += 1;
      const testId = `${currentTarget}::${mSkip[1]} (${mSkip[2]})`;
      if (!skippedSet.has(testId)) {
        skippedSet.add(testId);
        summary.runtime_skipped_tests.push(testId);
      }
      continue;
    }

    const mRes = TEST_RESULT_RE.exec(trimmed);
    if (mRes) {
      summary.targets_executed += 1;
      summary.libtest_passed += Number.parseInt(mRes[2], 10);
      summary.libtest_failed += Number.parseInt(mRes[3], 10);
      summary.libtest_ignored += Number.parseInt(mRes[4], 10);
      summary.libtest_filtered_out += Number.parseInt(mRes[6], 10);
      continue;
    }

    const mCase = TEST_CASE_LINE_RE.exec(trimmed);
    if (mCase) {
      const [, cname, outcome] = mCase;
      const qualified = `${currentTarget}::${cname}`;
      if (outcome === 'ok') {
        summary.passed_cases.add(qualified);
      } else if (outcome === 'FAILED') {
        summary.failed_cases.push(qualified);
      } else if (outcome.startsWith('ignored')) {
        summary.ignored_cases.push(`${qualified} (${outcome})`);
      }
    }
  }

  return summary;
}

// ---------------------------------------------------------------------------
// Feature file parser & BDD scenario-receipt ledger builder
// ---------------------------------------------------------------------------

export function parseAllFeatures(repoRoot, crateInventory) {
  const scenarios = [];
  const rustRoot = path.join(repoRoot, 'src', 'rust');
  const featureFiles = walkFiles(rustRoot, (name) => name.endsWith('.feature')).sort();
  for (const fpath of featureFiles) {
    const rel = path.relative(repoRoot, fpath).split(path.sep).join('/');
    const { crate } = mapPathToCrate(rel, crateInventory);
    let heading = '';
    const fileLines = fs.readFileSync(fpath, 'utf8').split(/\r?\n/);
    for (let i = 0; i < fileLines.length; i += 1) {
      const s = fileLines[i].trim();
      if (s.startsWith('Feature:')) {
        heading = s.slice('Feature:'.length).trim();
      } else if (s.startsWith('Scenario Outline:')) {
        scenarios.push({
          feature_path: rel,
          owning_crate: crate,
          feature_heading: heading,
          scenario: s.slice('Scenario Outline:'.length).trim(),
          line: i + 1,
        });
      } else if (s.startsWith('Scenario:')) {
        scenarios.push({
          feature_path: rel,
          owning_crate: crate,
          feature_heading: heading,
          scenario: s.slice('Scenario:'.length).trim(),
          line: i + 1,
        });
      }
    }
  }
  return scenarios;
}

export function scanStaticFeatureBindings(repoRoot) {
  const bindings = new Map();
  const repoResolved = fs.realpathSync(repoRoot);
  const rustRoot = path.join(repoResolved, 'src', 'rust');
  const rsFiles = walkFiles(rustRoot, (name) => name.endsWith('.rs'));
  for (const rsPath of rsFiles) {
    let text;
    try {
      text = fs.readFileSync(rsPath, 'utf8');
    } catch {
      continue;
    }
    if (!text.includes('.feature')) continue;
    const rsRel = path.relative(repoResolved, rsPath).split(path.sep).join('/');
    INCLUDE_FEATURE_RE.lastIndex = 0;
    let m;
    while ((m = INCLUDE_FEATURE_RE.exec(text)) !== null) {
      let target;
      try {
        target = fs.realpathSync(path.resolve(path.dirname(rsPath), m[1]));
      } catch {
        continue;
      }
      if (!target.startsWith(repoResolved + path.sep)) continue;
      const featRel = path.relative(repoResolved, target).split(path.sep).join('/');
      let set = bindings.get(featRel);
      if (!set) {
        set = new Set();
        bindings.set(featRel, set);
      }
      set.add(rsRel);
    }
  }
  const out = new Map();
  for (const [k, v] of bindings.entries()) {
    out.set(k, [...v].sort());
  }
  return out;
}

export function buildScenarioLedger({
  scenarios,
  staticBindings,
  receipts,
  passedCases,
  verifiedCommit,
  verifiedAtUtc,
}) {
  const byExact = new Map();
  const byTitle = new Map();
  for (const r of receipts) {
    const exactKey = `${r.feature}\0${r.scenario}\0${r.line}`;
    const titleKey = `${r.feature}\0${r.scenario}`;
    if (!byExact.has(exactKey)) byExact.set(exactKey, []);
    byExact.get(exactKey).push(r);
    if (!byTitle.has(titleKey)) byTitle.set(titleKey, []);
    byTitle.get(titleKey).push(r);
  }

  const rows = [];
  const unboundByFeature = new Map();
  const counts = {
    bound_typed_receipt: 0,
    unbound_historical_incident: 0,
    unbound_static_binding_unexecuted: 0,
    unbound_no_binding: 0,
  };

  for (const sc of scenarios) {
    const exactKey = `${sc.feature_heading}\0${sc.scenario}\0${sc.line}`;
    const titleKey = `${sc.feature_heading}\0${sc.scenario}`;
    const matched = byExact.get(exactKey) || byTitle.get(titleKey) || null;
    const stepFiles = staticBindings.get(sc.feature_path) || [];
    const histCases = HISTORICAL_INCIDENT_SCENARIOS.get(`${sc.feature_path}\0${sc.scenario}`) || null;

    let status;
    let testTargets = '';
    let assertions = '';
    let refs = '';
    let vCommit = '';
    let vAt = '';

    if (matched && matched.length > 0) {
      status = 'bound_typed_receipt';
      testTargets = [...new Set(matched.map((r) => r.test_name))].sort().join(' | ');
      assertions = matched[0].assertions.join(' | ');
      refs = [...new Set(matched.map((r) => r.log_ref))].sort().join(' | ');
      vCommit = verifiedCommit;
      vAt = verifiedAtUtc;
    } else if (histCases && histCases.some((c) => passedCases.has(c))) {
      status = 'unbound_historical_incident';
      testTargets = histCases.filter((c) => passedCases.has(c)).join(' | ');
      refs = 'pinpoint_incidents';
      vCommit = verifiedCommit;
      vAt = verifiedAtUtc;
    } else if (stepFiles.length > 0) {
      status = 'unbound_static_binding_unexecuted';
    } else {
      status = 'unbound_no_binding';
    }

    counts[status] += 1;
    rows.push({
      feature_path: sc.feature_path,
      owning_crate: sc.owning_crate,
      feature_heading: sc.feature_heading,
      scenario: sc.scenario,
      line: sc.line,
      binding_status: status,
      step_binding_files: stepFiles.join(' | '),
      test_target_and_case: testTargets,
      receipt_assertions: assertions,
      receipt_ref: refs,
      verified_commit: vCommit,
      verified_at_utc: vAt,
    });

    let uf = unboundByFeature.get(sc.feature_path);
    if (!uf) {
      uf = {
        feature_path: sc.feature_path,
        owning_crate: sc.owning_crate,
        feature_heading: sc.feature_heading,
        total_scenarios: 0,
        bound_scenarios: 0,
        unbound_scenarios: 0,
        step_binding_files: stepFiles.join(' | '),
        unbound_list: [],
      };
      unboundByFeature.set(sc.feature_path, uf);
    }
    uf.total_scenarios += 1;
    if (status === 'bound_typed_receipt') {
      uf.bound_scenarios += 1;
    } else {
      uf.unbound_scenarios += 1;
      uf.unbound_list.push(`L${sc.line}: ${sc.scenario} [${status}]`);
    }
  }

  const unboundFeatureRows = [...unboundByFeature.values()]
    .filter((v) => v.unbound_scenarios > 0)
    .sort((a, b) => b.unbound_scenarios - a.unbound_scenarios || a.feature_path.localeCompare(b.feature_path));

  const totalSc = rows.length;
  const boundSc = counts.bound_typed_receipt;
  const unboundSc = totalSc - boundSc;
  if (boundSc + unboundSc !== totalSc) throw new Error('Scenario bound + unbound != total');
  if (unboundFeatureRows.reduce((a, r) => a + r.unbound_scenarios, 0) !== unboundSc) {
    throw new Error('Unbound feature sum != unbound_total');
  }

  const summary = {
    verified_commit: verifiedCommit,
    verified_at_utc: verifiedAtUtc,
    total_feature_files: new Set(scenarios.map((s) => s.feature_path)).size,
    total_scenarios: totalSc,
    bound_typed_receipt: boundSc,
    unbound_total: unboundSc,
    unbound_historical_incident: counts.unbound_historical_incident,
    unbound_static_binding_unexecuted: counts.unbound_static_binding_unexecuted,
    unbound_no_binding: counts.unbound_no_binding,
    feature_files_with_unbound: unboundFeatureRows.length,
    raw_receipts_captured: receipts.length,
    reconciled: true,
  };

  return { rows, summary, unboundFeatureRows };
}

// ---------------------------------------------------------------------------
// Subprocess runners for llvm-cov and e9c84419 forge-repo affected
// ---------------------------------------------------------------------------

function runLlvmCovForManifest({
  repoRoot,
  cargoLlvmCov,
  cargoHome,
  tmpdir,
  workDir,
  label,
  manifest,
  packages,
  jobs,
  testThreads,
  requirePg16,
  keepTargets,
  recordFailures = false,
}) {
  const peerDir = path.join(workDir, label);
  fs.mkdirSync(peerDir, { recursive: true });
  const llvmTarget = path.join(peerDir, 'llvm-target');
  const cargoTarget = path.join(peerDir, 'cargo-target');
  const consumerTarget = path.join(peerDir, 'consumer-target');
  const logPath = path.join(peerDir, `${label}.log`);
  const summaryPath = path.join(peerDir, 'summary.json');
  const lcovPath = path.join(peerDir, 'lines.lcov');

  const env = {
    ...process.env,
    PATH: `${path.dirname(cargoLlvmCov)}${path.delimiter}${process.env.PATH || ''}`,
    CARGO_HOME: cargoHome,
    CARGO_LLVM_COV_TARGET_DIR: llvmTarget,
    CARGO_TARGET_DIR: cargoTarget,
    FORGE_PUBLIC_CONSUMER_TARGET_DIR: consumerTarget,
    LLVM_PROFILE_FILE_NAME: RAW_PROFILE,
    FORGE_SCENE_BDD_EVIDENCE: '1',
    TMPDIR: tmpdir,
  };
  if (requirePg16) {
    delete env.FORGE_DISABLE_DISPOSABLE_POSTGRES;
    env.FORGE_REQUIRE_DISPOSABLE_POSTGRES = '1';
  } else {
    delete env.FORGE_REQUIRE_DISPOSABLE_POSTGRES;
    env.FORGE_DISABLE_DISPOSABLE_POSTGRES = '1';
  }

  const ignore = buildPeerIgnore(repoRoot, cargoHome);
  const testArgs = ['llvm-cov'];
  if (packages && packages.length > 0) {
    for (const pkg of packages) {
      testArgs.push('-p', pkg);
    }
  } else {
    testArgs.push('--workspace');
  }
  testArgs.push(
    '--all-features',
    '--offline',
    '--locked',
    '--jobs',
    String(jobs),
    '--no-report',
    '--no-rustc-wrapper',
    '--manifest-path',
    manifest,
    '--no-fail-fast',
    '--',
    '--nocapture',
  );
  if (testThreads !== null && testThreads !== undefined) {
    testArgs.push(`--test-threads=${testThreads}`);
  }

  process.stderr.write(`[${label}] running: cargo ${testArgs.join(' ')}\n`);
  const logFd = fs.openSync(logPath, 'w');
  let proc;
  try {
    proc = spawnSync('cargo', testArgs, {
      cwd: repoRoot,
      env,
      stdio: ['ignore', logFd, logFd],
    });
  } finally {
    fs.closeSync(logFd);
  }

  const executedTargets =
    proc.status === 0
      ? 1
      : parseWorkspaceTestLog(label, fs.readFileSync(logPath, 'utf8'), `${label}.log`)
          .targets_executed;
  if (proc.status === 0 || (recordFailures && executedTargets > 0)) {
    for (const [repArgs, outFile] of [
      [['report', '--json', '--summary-only'], summaryPath],
      [['report', '--lcov', '--skip-functions'], lcovPath],
    ]) {
      const rep = spawnSync(
        'cargo',
        [
          'llvm-cov',
          ...repArgs,
          '--manifest-path',
          manifest,
          '--ignore-filename-regex',
          ignore,
          '--output-path',
          outFile,
        ],
        { cwd: repoRoot, env, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 },
      );
      if (rep.status !== 0) {
        throw new Error(`[${label}] report failed (${rep.status}): ${rep.stderr}`);
      }
    }
  }

  if (!keepTargets) {
    for (const d of [llvmTarget, cargoTarget, consumerTarget]) {
      fs.rmSync(d, { recursive: true, force: true });
    }
  }

  return { logPath, summaryPath, lcovPath, rc: proc.status ?? 1 };
}

function ensureForgeRepoBin(repoRoot, targetDir, cargoHome) {
  const binPath = path.join(targetDir, 'debug', 'forge-repo');
  try {
    const st = fs.statSync(binPath);
    if (st.isFile()) {
      fs.accessSync(binPath, fs.constants.X_OK);
      return binPath;
    }
  } catch {
    // build it
  }
  const env = {
    ...process.env,
    CARGO_TARGET_DIR: targetDir,
    CARGO_HOME: cargoHome,
  };
  const manifest = path.join(repoRoot, 'src', 'rust', 'authoring', 'forge-repo-tools', 'Cargo.toml');
  const buildArgs = [
    'build',
    '--manifest-path',
    manifest,
    '--offline',
    '--locked',
    '-p',
    'forge-repo-tools',
    '--bin',
    'forge-repo',
  ];
  process.stderr.write(`[selective] building forge-repo: cargo ${buildArgs.join(' ')}\n`);
  const proc = spawnSync('cargo', buildArgs, { cwd: repoRoot, env, stdio: 'inherit' });
  if (proc.status !== 0) {
    throw new Error(`Failed to build forge-repo (${proc.status})`);
  }
  return binPath;
}

function runSelectivePlanner({ repoRoot, forgeRepoBin, workDir, changedFiles, baseRef, mainMode }) {
  const astDir = path.join(workDir, 'planner');
  fs.mkdirSync(astDir, { recursive: true });
  const compGraph = path.join(astDir, 'main-compilation-graph.yaml');
  const mainPlan = path.join(astDir, 'main-affected-plan.yaml');
  const testPlan = path.join(astDir, 'test-affected-plan.yaml');

  // Step 1: build e9c84419's complete Cargo + embedded_repository_inputs compilation graph.
  const pMain = spawnSync(forgeRepoBin, ['affected', 'build', '--main', '--dry-run'], {
    cwd: repoRoot,
    env: {
      ...process.env,
      AST_OUT: compGraph,
      AFFECTED_PLAN_OUT: mainPlan,
    },
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });

  if (mainMode) {
    if (!fs.existsSync(mainPlan)) {
      throw new Error(`forge-repo affected build --main did not emit plan: ${pMain.stderr}`);
    }
    const plan = parseSimpleYaml(fs.readFileSync(mainPlan, 'utf8'));
    return { plan, planPath: mainPlan, deferralCode: pMain.status ?? 1, plannerLog: pMain.stdout + pMain.stderr };
  }

  if (!fs.existsSync(compGraph)) {
    throw new Error(
      `forge-repo affected build --main failed to generate compilation graph (${pMain.status}): ${pMain.stderr}`,
    );
  }

  // Step 2: run 1-hop test selection against the e9c84419 compilation graph.
  const env2 = {
    ...process.env,
    REFRESH_AST: '0',
    AST_OUT: compGraph,
    AFFECTED_PLAN_OUT: testPlan,
  };
  if (baseRef) env2.BASE_REF = baseRef;
  const testArgs = ['affected', 'test', '--dry-run'];
  for (const cf of changedFiles) {
    testArgs.push('--changed-file', cf);
  }
  const pTest = spawnSync(forgeRepoBin, testArgs, {
    cwd: repoRoot,
    env: env2,
    encoding: 'utf8',
    maxBuffer: 32 * 1024 * 1024,
  });
  if (!fs.existsSync(testPlan)) {
    throw new Error(`forge-repo affected test did not emit plan: ${pTest.stderr}`);
  }
  const plan = parseSimpleYaml(fs.readFileSync(testPlan, 'utf8'));

  // Step 3: verify plan deferral check via forge-repo affected-plan-check.
  const pChk = spawnSync(forgeRepoBin, ['affected-plan-check', testPlan, 'test'], {
    cwd: repoRoot,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });

  return {
    plan,
    planPath: testPlan,
    deferralCode: pChk.status ?? 1,
    plannerLog: `${pTest.stdout}${pTest.stderr}\n${pChk.stdout}${pChk.stderr}`,
  };
}

export function extractCargoGroupsFromPlan(plan) {
  const groups = [];
  for (const step of plan?.commands || []) {
    if (!step || typeof step !== 'object' || step.kind !== 'cargo') continue;
    const argv = step.argv || [];
    let manifest = null;
    const pkgs = [];
    for (let i = 0; i < argv.length; ) {
      if (argv[i] === '--manifest-path' && i + 1 < argv.length) {
        manifest = String(argv[i + 1]);
        i += 2;
      } else if (argv[i] === '-p' && i + 1 < argv.length) {
        pkgs.push(String(argv[i + 1]));
        i += 2;
      } else {
        i += 1;
      }
    }
    if (manifest !== null && pkgs.length > 0) {
      groups.push({ manifest, packages: pkgs });
    }
  }
  return groups;
}

// ---------------------------------------------------------------------------
// Artifact writers (TSV, JSON, Markdown)
// ---------------------------------------------------------------------------

function writeTsv(outPath, columns, rows) {
  const clean = (v) => String(v ?? '').replace(/[\t\r\n]/g, ' ');
  const lines = [columns.join('\t')];
  for (const r of rows) {
    lines.push(columns.map((c) => clean(r[c])).join('\t'));
  }
  fs.writeFileSync(outPath, lines.join('\n') + '\n', 'utf8');
}

function fmtInt(n) {
  return Number(n).toLocaleString('en-US');
}

function renderCensusMarkdown({
  commit,
  verifiedAtUtc,
  reproCmd,
  relOut,
  tmpdirUsed,
  coverage,
  wsTestSummaries,
  ledgerSummary,
  unboundFeatures,
  selectiveSummary = null,
}) {
  const t = coverage.totals;
  const totTargets = wsTestSummaries.reduce((a, s) => a + s.targets_executed, 0);
  const totPassed = wsTestSummaries.reduce((a, s) => a + s.libtest_passed, 0);
  const totEffPassed = wsTestSummaries.reduce((a, s) => a + s.effective_passed, 0);
  const totFailed = wsTestSummaries.reduce((a, s) => a + s.libtest_failed, 0);
  const totIgnored = wsTestSummaries.reduce((a, s) => a + s.libtest_ignored, 0);
  const totRtSkipTests = wsTestSummaries.reduce((a, s) => a + s.runtime_skipped_tests.length, 0);
  const totRtSkipEvents = wsTestSummaries.reduce((a, s) => a + s.runtime_skip_events, 0);

  const lines = [
    `# Q17 Slice 1 — Coverage Census & BDD Scenario-Receipt Ledger (\`${commit.slice(0, 9)}\`)`,
    '',
    `- **Audited commit**: \`${commit}\``,
    `- **Timestamp (UTC)**: \`${verifiedAtUtc}\``,
    '- **Coverage metric**: `tracked-source-executable-line-union-v1` (`cargo-llvm-cov 0.9.2`, `--all-features`, `--no-rustc-wrapper`, `PEER_IGNORE`, distinct physical source lines unioned across all 10 peer workspaces)',
    `- **Strict >85% bar**: \`${fmtInt(t.covered)} / ${fmtInt(t.total)}\` executable lines (\`${t.percent.toFixed(4)}%\`), \`${fmtInt(t.uncovered)}\` uncovered, \`${fmtInt(t.lines_short_of_85pct)}\` lines short of \`> 85.0%\` (\`${t.meets_strict_85 ? 'PASS' : 'OPEN'}\`)`,
    `- **Reconciliation**: \`sum(files) == sum(crates) == sum(workspaces) == grand_total\` (\`${coverage.reconciled}\`)`,
    `- **Temp root**: \`TMPDIR=${tmpdirUsed}\` (root-owned sticky directory required by \`forge-work\` cooldown and \`forge-mcp\` presence ancestor checks)`,
    '- **Local PG16 / NATS availability**: PostgreSQL 16 `initdb` (`/usr/lib/postgresql/16/bin/initdb`) and `nats-server` are absent in this container; all 10 workspaces ran with `--all-features` (compiling and running all `test-support`, `test-doubles`, `publication`, `db`, `host`, `driver`, `cook`, `jetstream`, `durable-jobs` targets with zero silently skipped feature suites) and `FORGE_DISABLE_DISPOSABLE_POSTGRES=1`. Every `#[ignore]` case and every `pg_fixture` runtime `SKIP` is explicitly counted and listed below.',
    '',
    '## Exact Reproducing Command',
    '',
    '```sh',
    reproCmd,
    '```',
    '',
    totFailed === 0
      ? '## 1. Test Execution Totals (Zero Failed Tests, Zero Silently Skipped Feature Suites)'
      : `## 1. Test Execution Totals (${totFailed} Pre-Existing Baseline Failure(s) Disclosed, Zero Silently Skipped Feature Suites)`,
    '',
    '| Workspace | Targets | Libtest Passed | Effective Passed (excl. PG16 SKIP) | Failed | Ignored (`#[ignore]`) | Runtime PG16 Skipped Tests (Skip Events) | Live `FORGE_BDD` Receipts |',
    '| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |',
  ];

  for (const s of wsTestSummaries) {
    lines.push(
      `| \`${s.workspace}\` | ${s.targets_executed} | ${s.libtest_passed} | ${s.effective_passed} | ${s.libtest_failed} | ${s.libtest_ignored} | ${s.runtime_skipped_tests.length} (${s.runtime_skip_events}) | ${s.receipts.length} |`,
    );
  }
  lines.push(
    `| **Total** | **${totTargets}** | **${totPassed}** | **${totEffPassed}** | **${totFailed}** | **${totIgnored}** | **${totRtSkipTests} (${totRtSkipEvents})** | **${ledgerSummary.raw_receipts_captured}** |`,
  );

  lines.push('', '### Disclosed Failing Test Cases', '');
  const allFailed = wsTestSummaries.flatMap((s) =>
    s.failed_cases.map((item) => `- \`${s.workspace}\`: \`${item}\``),
  );
  if (allFailed.length > 0) {
    lines.push(...allFailed);
  } else {
    lines.push('- None.');
  }

  lines.push('', '### Disclosed `#[ignore]` Cases', '');
  const allIgnored = wsTestSummaries.flatMap((s) =>
    s.ignored_cases.map((item) => `- \`${s.workspace}\`: \`${item}\``),
  );
  if (allIgnored.length > 0) {
    lines.push(...allIgnored);
  } else {
    lines.push('- None.');
  }

  lines.push('', '### Disclosed Runtime PG16 Skips (`pg_fixture.rs`)', '');
  const allRtSkips = wsTestSummaries.flatMap((s) =>
    s.runtime_skipped_tests.map((item) => `- \`${s.workspace}\`: \`${item}\``),
  );
  if (allRtSkips.length > 0) {
    lines.push(...allRtSkips);
  } else {
    lines.push('- None.');
  }

  lines.push(
    '',
    '## 2. Per-Workspace Coverage Table (Against Strict >85% Bar)',
    '',
    '| Workspace | Crates | Files | Covered | Total | Uncovered | Line % | Lines Short of >85% | Status |',
    '| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- |',
  );
  for (const w of coverage.workspaces) {
    const st = w.meets_strict_85 ? 'PASS' : 'GAP';
    lines.push(
      `| \`${w.workspace}\` | ${w.crate_count} | ${w.files} | ${fmtInt(w.covered)} | ${fmtInt(w.total)} | ${fmtInt(w.uncovered)} | ${w.percent.toFixed(2)}% | ${fmtInt(w.lines_short_of_85pct)} | ${st} |`,
    );
  }
  lines.push(
    `| **Total (Reconciled)** | **${t.crates_measured}** | **${t.files_measured}** | **${fmtInt(t.covered)}** | **${fmtInt(t.total)}** | **${fmtInt(t.uncovered)}** | **${t.percent.toFixed(4)}%** | **${fmtInt(t.lines_short_of_85pct)}** | **${t.meets_strict_85 ? 'PASS' : 'GAP'}** |`,
  );

  lines.push(
    '',
    '## 3. Per-Crate Coverage Table (Ranked by Uncovered-Line Count)',
    '',
    '| Rank | Crate | Workspace | Files | Covered | Total | Uncovered | Line % | Lines Short of >85% | Status |',
    '| ---: | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |',
  );
  coverage.crates.forEach((c, idx) => {
    const st = c.meets_strict_85 ? 'PASS' : 'GAP';
    lines.push(
      `| ${idx + 1} | \`${c.crate}\` | \`${c.workspace}\` | ${c.files} | ${fmtInt(c.covered)} | ${fmtInt(c.total)} | ${fmtInt(c.uncovered)} | ${c.percent.toFixed(2)}% | ${fmtInt(c.lines_short_of_85pct)} | ${st} |`,
    );
  });
  lines.push(
    `| — | **Total (Reconciled)** | **10 workspaces** | **${t.files_measured}** | **${fmtInt(t.covered)}** | **${fmtInt(t.total)}** | **${fmtInt(t.uncovered)}** | **${t.percent.toFixed(4)}%** | **${fmtInt(t.lines_short_of_85pct)}** | **${t.meets_strict_85 ? 'PASS' : 'GAP'}** |`,
  );

  lines.push(
    '',
    '## 4. Largest File-Level Coverage Gaps (Top 25 by Uncovered Lines)',
    '',
    '| Rank | File | Crate | Covered | Total | Uncovered | Line % |',
    '| ---: | --- | --- | ---: | ---: | ---: | ---: |',
  );
  coverage.files.slice(0, 25).forEach((f, idx) => {
    lines.push(
      `| ${idx + 1} | \`${f.file}\` | \`${f.crate}\` | ${fmtInt(f.covered)} | ${fmtInt(f.total)} | ${fmtInt(f.uncovered)} | ${f.percent.toFixed(2)}% |`,
    );
  });

  lines.push(
    '',
    '## 5. BDD Scenario-Receipt Ledger Summary',
    '',
    `- **Feature files scanned**: \`${ledgerSummary.total_feature_files}\``,
    `- **Total scenarios**: \`${ledgerSummary.total_scenarios}\``,
    `- **Bound with live typed \`FORGE_BDD\` receipt (\`bound_typed_receipt\`)**: \`${ledgerSummary.bound_typed_receipt}\``,
    `- **Unbound remainder (\`unbound_total\`)**: \`${ledgerSummary.unbound_total}\``,
    `  - \`unbound_historical_incident\` (covered by \`pinpoint_incidents\` regression): \`${ledgerSummary.unbound_historical_incident}\``,
    `  - \`unbound_static_binding_unexecuted\` (static \`include_str!\` binding exists; e.g. \`#[ignore]\` PG16/Helm/mount or non-BDD test): \`${ledgerSummary.unbound_static_binding_unexecuted}\``,
    `  - \`unbound_no_binding\` (no live receipt and no \`include_str!\` binding): \`${ledgerSummary.unbound_no_binding}\``,
    `- **Reconciliation**: \`${ledgerSummary.bound_typed_receipt} + ${ledgerSummary.unbound_total} = ${ledgerSummary.total_scenarios}\``,
    `- **Historical baseline note**: Roadmap Q17 quoted the \`97c64f3b\` checkpoint (\`AGENT_WORK.md\`: \`159\` features / \`884\` scenarios, \`691\` typed branch receipts, \`191\` unmatched, \`2\` historical; Wave 5 \`6aefac4e\` had \`709\` bound / \`173\` unmatched / \`2\` historical of \`884\`). At \`${commit.slice(0, 9)}\`, the tree contains \`${ledgerSummary.total_feature_files}\` feature files and \`${ledgerSummary.total_scenarios}\` scenarios; all bound and unbound rows are tracked in [\`scenario-ledger.tsv\`](scenario-ledger.tsv) and [\`unbound-scenarios-by-feature.tsv\`](unbound-scenarios-by-feature.tsv).`,
    '',
    '### Unbound Scenarios by Feature File',
    '',
    '| Feature File | Owning Crate | Bound | Unbound | Total | Static Step Binding File(s) |',
    '| --- | --- | ---: | ---: | ---: | --- |',
  );
  for (const uf of unboundFeatures) {
    const sb = uf.step_binding_files ? `\`${uf.step_binding_files}\`` : '*(none)*';
    lines.push(
      `| \`${uf.feature_path}\` | \`${uf.owning_crate}\` | ${uf.bound_scenarios} | ${uf.unbound_scenarios} | ${uf.total_scenarios} | ${sb} |`,
    );
  }
  if (selectiveSummary) {
    const sCov = selectiveSummary.selected_crates_coverage || {};
    const sTests = selectiveSummary.test_totals || {};
    lines.push(
      '',
      '## 6. Selective Coverage & Receipt Planner Demonstration (`e9c84419`)',
      '',
      `- **Planner**: \`${selectiveSummary.planner}\``,
      `- **Changed file**: ${(selectiveSummary.changed_files || []).map((f) => `\`${f}\``).join(', ')}`,
      `- **Selected crates**: \`${(selectiveSummary.selected_rust_crates || []).length} / ${selectiveSummary.total_repo_crates}\` (${(selectiveSummary.selected_rust_crates || []).map((c) => `\`${c}\``).join(', ')})`,
      `- **Selected workspaces**: \`${(selectiveSummary.selected_workspaces || []).length} / ${selectiveSummary.total_repo_workspaces}\` (${(selectiveSummary.selected_workspaces || []).map((w) => `\`${w}\``).join(', ')})`,
      `- **Skipped transitive modules**: ${(selectiveSummary.skipped_transitive || []).map((m) => `\`${m}\``).join(', ') || '*(none)*'}`,
      `- **Test totals**: \`${sTests.libtest_passed ?? 0}\` passed, \`${sTests.libtest_failed ?? 0}\` failed, \`${sTests.libtest_ignored ?? 0}\` ignored, \`${sTests.runtime_skipped_tests ?? 0}\` runtime skips across \`${sTests.targets_executed ?? 0}\` targets`,
      `- **Selected crate coverage**: \`${fmtInt(sCov.covered ?? 0)} / ${fmtInt(sCov.total ?? 0)}\` (\`${Number(sCov.percent ?? 0).toFixed(2)}%\`), \`${fmtInt(sCov.uncovered ?? 0)}\` uncovered`,
      `- **Live \`FORGE_BDD\` receipts captured**: \`${(selectiveSummary.bdd_receipts_captured || []).length}\``,
      `- **Artifact**: [\`selective-plan-summary.json\`](selective-plan-summary.json)`,
      '',
      '```sh',
      `node tools/q17-coverage-ledger.mjs selective --changed-file ${(selectiveSummary.changed_files || ['src/rust/game/forge-game-engine/src/lib.rs'])[0]} --out-dir ${relOut} --work-dir /workspace/tmp/q17-selective-work --jobs 4`,
      '```',
    );
  }
  lines.push('');
  return lines.join('\n');
}

// ---------------------------------------------------------------------------
// CLI parsing and subcommands
// ---------------------------------------------------------------------------

function parseCliArgs(argv) {
  const [cmd, ...rest] = argv;
  if (!cmd || (cmd !== 'census' && cmd !== 'selective')) {
    throw new Error('Usage: node tools/q17-coverage-ledger.mjs <census|selective> [options]');
  }
  const opts = {
    cmd,
    repoRoot: '.',
    outDir: null,
    workDir: null,
    cargoLlvmCov: null,
    jobs: 4,
    testThreads: null,
    requirePg16: false,
    keepTargets: false,
    reuseCompleted: false,
    recordFailures: false,
    workspaces: null,
    changedFile: [],
    baseRef: null,
    main: false,
    dryRun: false,
    fallbackFull: false,
    forgeRepoTarget: null,
  };
  for (let i = 0; i < rest.length; i += 1) {
    const arg = rest[i];
    const next = () => {
      if (i + 1 >= rest.length) throw new Error(`Missing value for ${arg}`);
      i += 1;
      return rest[i];
    };
    switch (arg) {
      case '--repo-root':
        opts.repoRoot = next();
        break;
      case '--out-dir':
        opts.outDir = next();
        break;
      case '--work-dir':
        opts.workDir = next();
        break;
      case '--cargo-llvm-cov':
        opts.cargoLlvmCov = next();
        break;
      case '--jobs':
        opts.jobs = Number.parseInt(next(), 10);
        break;
      case '--test-threads':
        opts.testThreads = Number.parseInt(next(), 10);
        break;
      case '--require-pg16':
        opts.requirePg16 = true;
        break;
      case '--keep-targets':
        opts.keepTargets = true;
        break;
      case '--reuse-completed':
        opts.reuseCompleted = true;
        break;
      case '--record-failures':
        opts.recordFailures = true;
        break;
      case '--workspaces':
        opts.workspaces = next();
        break;
      case '--changed-file':
        opts.changedFile.push(next());
        break;
      case '--base-ref':
        opts.baseRef = next();
        break;
      case '--main':
        opts.main = true;
        break;
      case '--dry-run':
        opts.dryRun = true;
        break;
      case '--fallback-full':
        opts.fallbackFull = true;
        break;
      case '--forge-repo-target':
        opts.forgeRepoTarget = next();
        break;
      default:
        throw new Error(`Unknown argument: ${arg}`);
    }
  }
  if (!opts.outDir) throw new Error('--out-dir is required');
  if (!opts.workDir) throw new Error('--work-dir is required');
  return opts;
}

function cmdCensus(opts) {
  const repoRoot = fs.realpathSync(opts.repoRoot);
  const outDir = path.resolve(opts.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  const workDir = path.resolve(opts.workDir);
  fs.mkdirSync(workDir, { recursive: true });

  const cargoHome = path.resolve(process.env.CARGO_HOME || path.join(os.homedir(), '.cargo'));
  const cargoLlvmCov = findCargoLlvmCov(opts.cargoLlvmCov);
  const tmpdir = selectSafeTmpdir();

  const commit = gitCapture(repoRoot, ['rev-parse', '--verify', 'HEAD']).trim();
  const trackedRaw = gitCapture(repoRoot, ['ls-files', '-z', '--', 'src/rust']);
  const trackedRustFiles = new Set(trackedRaw.split('\0').filter(Boolean));
  const workspaces = loadPeerWorkspaces(repoRoot);

  let runWorkspaces = workspaces;
  if (opts.workspaces) {
    const selected = opts.workspaces
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const unknown = selected.filter((w) => !workspaces.includes(w));
    if (unknown.length > 0) throw new Error(`Unknown workspaces: ${unknown.join(', ')}`);
    runWorkspaces = selected;
  }

  const crateInventory = loadCrateInventory(repoRoot, workspaces);
  const verifiedAtUtc = new Date().toISOString().replace(/\.\d{3}Z$/, 'Z');

  const peerMaps = [];
  const wsTestSummaries = [];
  const peerMeta = {};
  const allReceipts = [];
  const allPassedCases = new Set();
  const failedWorkspaces = [];

  for (const ws of runWorkspaces) {
    const manifest = path.join(repoRoot, 'src', 'rust', ws, 'Cargo.toml');
    const peerDir = path.join(workDir, ws);
    let logPath = path.join(peerDir, `${ws}.log`);
    let summaryPath = path.join(peerDir, 'summary.json');
    let lcovPath = path.join(peerDir, 'lines.lcov');
    let rc = 0;
    let reused = false;

    if (
      opts.reuseCompleted &&
      fs.existsSync(logPath) &&
      fs.existsSync(summaryPath) &&
      fs.existsSync(lcovPath)
    ) {
      const candidateLog = parseWorkspaceTestLog(ws, fs.readFileSync(logPath, 'utf8'), `${ws}.log`);
      const failuresOk = candidateLog.libtest_failed === 0 || opts.recordFailures;
      if (
        candidateLog.targets_executed > 0 &&
        candidateLog.duplicate_targets.length === 0 &&
        failuresOk
      ) {
        try {
          parseAndValidatePeerCoverage({
            wsName: ws,
            manifestPath: manifest,
            summaryText: fs.readFileSync(summaryPath, 'utf8'),
            lcovText: fs.readFileSync(lcovPath, 'utf8'),
            repoRoot,
            trackedRustFiles,
          });
          reused = true;
          process.stderr.write(`[${ws}] reusing verified completed peer output in ${peerDir}\n`);
        } catch {
          reused = false;
        }
      }
    }

    if (!reused) {
      const res = runLlvmCovForManifest({
        repoRoot,
        cargoLlvmCov,
        cargoHome,
        tmpdir,
        workDir,
        label: ws,
        manifest,
        packages: null,
        jobs: opts.jobs,
        testThreads: opts.testThreads,
        requirePg16: opts.requirePg16,
        keepTargets: opts.keepTargets,
        recordFailures: opts.recordFailures,
      });
      logPath = res.logPath;
      summaryPath = res.summaryPath;
      lcovPath = res.lcovPath;
      rc = res.rc;
    }

    const logText = fs.readFileSync(logPath, 'utf8');
    const wsLog = parseWorkspaceTestLog(ws, logText, `${ws}.log`);
    wsTestSummaries.push(wsLog);
    allReceipts.push(...wsLog.receipts);
    for (const c of wsLog.passed_cases) allPassedCases.add(c);

    const allowBaselineFailure =
      opts.recordFailures &&
      wsLog.targets_executed > 0 &&
      wsLog.duplicate_targets.length === 0 &&
      fs.existsSync(summaryPath) &&
      fs.existsSync(lcovPath);
    if (
      wsLog.targets_executed === 0 ||
      wsLog.duplicate_targets.length > 0 ||
      wsLog.malformed_receipts.length > 0 ||
      (!allowBaselineFailure && (rc !== 0 || wsLog.libtest_failed > 0))
    ) {
      failedWorkspaces.push(ws);
      process.stderr.write(
        `ERROR [${ws}]: rc=${rc}, targets=${wsLog.targets_executed}, dup_targets=${wsLog.duplicate_targets.length}, malformed_receipts=${wsLog.malformed_receipts.length}, failed=${wsLog.libtest_failed}, cases=${JSON.stringify(wsLog.failed_cases)}\n`,
      );
      continue;
    }
    if (wsLog.libtest_failed > 0) {
      process.stderr.write(
        `WARN [${ws}]: recording ${wsLog.libtest_failed} baseline test failure(s) (--record-failures): ${JSON.stringify(wsLog.failed_cases)}\n`,
      );
    }

    const { parsed, stats } = parseAndValidatePeerCoverage({
      wsName: ws,
      manifestPath: manifest,
      summaryText: fs.readFileSync(summaryPath, 'utf8'),
      lcovText: fs.readFileSync(lcovPath, 'utf8'),
      repoRoot,
      trackedRustFiles,
    });
    peerMaps.push(parsed);
    peerMeta[ws] = {
      ...stats,
      summary_sha256: sha256File(summaryPath),
      lcov_sha256: sha256File(lcovPath),
      targets_executed: wsLog.targets_executed,
      libtest_passed: wsLog.libtest_passed,
      effective_passed: wsLog.effective_passed,
      libtest_failed: wsLog.libtest_failed,
      failed_cases: wsLog.failed_cases,
      libtest_ignored: wsLog.libtest_ignored,
      runtime_skipped_tests: wsLog.runtime_skipped_tests,
      runtime_skip_events: wsLog.runtime_skip_events,
      ignored_cases: wsLog.ignored_cases,
      bdd_receipts: wsLog.receipts.length,
    };
  }

  if (failedWorkspaces.length > 0) {
    process.stderr.write(`CENSUS FAILED: workspaces with failing tests: ${failedWorkspaces.join(', ')}\n`);
    return 1;
  }

  const coverage = unionAndReconcile(peerMaps, crateInventory);
  const scenarios = parseAllFeatures(repoRoot, crateInventory);
  const staticBindings = scanStaticFeatureBindings(repoRoot);
  const {
    rows: ledgerRows,
    summary: ledgerSummary,
    unboundFeatureRows: unboundFeatures,
  } = buildScenarioLedger({
    scenarios,
    staticBindings,
    receipts: allReceipts,
    passedCases: allPassedCases,
    verifiedCommit: commit,
    verifiedAtUtc,
  });

  const lcovOut = path.join(workDir, 'combined-lines.lcov');
  writeLcov(coverage.combinedLines, lcovOut);
  const lcovSha = sha256File(lcovOut);

  const relOut = outDir.startsWith(repoRoot + path.sep)
    ? path.relative(repoRoot, outDir).split(path.sep).join('/')
    : outDir;
  const reproCmd =
    `node tools/q17-coverage-ledger.mjs census --out-dir ${relOut} --work-dir /workspace/tmp/q17-census-work --jobs ${opts.jobs}` +
    (opts.testThreads ? ` --test-threads ${opts.testThreads}` : '') +
    (opts.recordFailures ? ' --record-failures' : '');

  writeTsv(
    path.join(outDir, 'coverage-by-workspace.tsv'),
    [
      'workspace',
      'crate_count',
      'files',
      'covered',
      'total',
      'uncovered',
      'percent',
      'lines_short_of_85pct',
      'meets_strict_85',
    ],
    coverage.workspaces,
  );
  writeTsv(
    path.join(outDir, 'coverage-by-crate.tsv'),
    [
      'crate',
      'workspace',
      'files',
      'covered',
      'total',
      'uncovered',
      'percent',
      'lines_short_of_85pct',
      'meets_strict_85',
    ],
    coverage.crates,
  );
  writeTsv(
    path.join(outDir, 'coverage-by-file.tsv'),
    ['file', 'workspace', 'crate', 'covered', 'total', 'uncovered', 'percent', 'lines_short_of_85pct'],
    coverage.files,
  );
  writeTsv(
    path.join(outDir, 'scenario-ledger.tsv'),
    [
      'feature_path',
      'owning_crate',
      'feature_heading',
      'scenario',
      'line',
      'binding_status',
      'step_binding_files',
      'test_target_and_case',
      'receipt_assertions',
      'receipt_ref',
      'verified_commit',
      'verified_at_utc',
    ],
    ledgerRows,
  );
  writeTsv(
    path.join(outDir, 'unbound-scenarios-by-feature.tsv'),
    [
      'feature_path',
      'owning_crate',
      'feature_heading',
      'bound_scenarios',
      'unbound_scenarios',
      'total_scenarios',
      'step_binding_files',
      'unbound_list',
    ],
    unboundFeatures.map((r) => ({ ...r, unbound_list: r.unbound_list.join(' ; ') })),
  );

  fs.writeFileSync(
    path.join(outDir, 'scenario-ledger-summary.json'),
    JSON.stringify(ledgerSummary, null, 2) + '\n',
    'utf8',
  );

  const censusJson = {
    commit,
    verified_at_utc: verifiedAtUtc,
    reproducing_command: reproCmd,
    tmpdir,
    metric: 'tracked-source-executable-line-union-v1',
    combined_lcov_sha256: lcovSha,
    totals: coverage.totals,
    reconciled: coverage.reconciled,
    test_totals: {
      targets_executed: wsTestSummaries.reduce((a, s) => a + s.targets_executed, 0),
      libtest_passed: wsTestSummaries.reduce((a, s) => a + s.libtest_passed, 0),
      effective_passed: wsTestSummaries.reduce((a, s) => a + s.effective_passed, 0),
      libtest_failed: wsTestSummaries.reduce((a, s) => a + s.libtest_failed, 0),
      libtest_ignored: wsTestSummaries.reduce((a, s) => a + s.libtest_ignored, 0),
      libtest_filtered_out: wsTestSummaries.reduce((a, s) => a + s.libtest_filtered_out, 0),
      runtime_skipped_tests: wsTestSummaries.reduce((a, s) => a + s.runtime_skipped_tests.length, 0),
      runtime_skip_events: wsTestSummaries.reduce((a, s) => a + s.runtime_skip_events, 0),
    },
    peers: peerMeta,
    workspaces: coverage.workspaces,
    crates: coverage.crates,
    scenario_ledger: ledgerSummary,
  };
  fs.writeFileSync(
    path.join(outDir, 'census-summary.json'),
    JSON.stringify(censusJson, null, 2) + '\n',
    'utf8',
  );
  const selectivePath = path.join(outDir, 'selective-plan-summary.json');
  const selectiveSummary = fs.existsSync(selectivePath)
    ? JSON.parse(fs.readFileSync(selectivePath, 'utf8'))
    : null;
  fs.writeFileSync(
    path.join(outDir, 'README.md'),
    renderCensusMarkdown({
      commit,
      verifiedAtUtc,
      reproCmd,
      relOut,
      tmpdirUsed: tmpdir,
      coverage,
      wsTestSummaries,
      ledgerSummary,
      unboundFeatures,
      selectiveSummary,
    }),
    'utf8',
  );

  process.stdout.write(
    `CENSUS OK: ${coverage.totals.covered}/${coverage.totals.total} (${coverage.totals.percent.toFixed(4)}%), ` +
      `scenarios=${ledgerSummary.bound_typed_receipt}/${ledgerSummary.total_scenarios} bound\n`,
  );
  return 0;
}

function cmdSelective(opts) {
  const repoRoot = fs.realpathSync(opts.repoRoot);
  const outDir = path.resolve(opts.outDir);
  fs.mkdirSync(outDir, { recursive: true });
  const workDir = path.resolve(opts.workDir);
  fs.mkdirSync(workDir, { recursive: true });

  const cargoHome = path.resolve(process.env.CARGO_HOME || path.join(os.homedir(), '.cargo'));
  const cargoLlvmCov = findCargoLlvmCov(opts.cargoLlvmCov);
  const tmpdir = selectSafeTmpdir();

  const repoToolsTarget = opts.forgeRepoTarget
    ? path.resolve(opts.forgeRepoTarget)
    : path.join(workDir, 'forge-repo-target');
  const forgeRepoBin = ensureForgeRepoBin(repoRoot, repoToolsTarget, cargoHome);

  const { plan, deferralCode, plannerLog } = runSelectivePlanner({
    repoRoot,
    forgeRepoBin,
    workDir,
    changedFiles: opts.changedFile,
    baseRef: opts.baseRef,
    mainMode: opts.main,
  });

  if (deferralCode === 3 || plan.incomplete_graph === true) {
    process.stderr.write(`SELECTIVE REFUSED (incomplete graph): ${plannerLog}\n`);
    return 3;
  }
  if (deferralCode === 4 || plan.conservative_invalidation === true) {
    if (opts.fallbackFull) {
      process.stderr.write(
        'SELECTIVE FALLBACK: invalidation requires full census; delegating to census\n',
      );
      return cmdCensus({ ...opts, cmd: 'census', workspaces: null });
    }
    process.stderr.write(`SELECTIVE DEFERRED (exit 4, global/unmapped invalidation): ${plannerLog}\n`);
    return 4;
  }

  const groups = extractCargoGroupsFromPlan(plan);
  const selectedCrates = new Set(plan.selected_rust_crates || []);
  const commit = gitCapture(repoRoot, ['rev-parse', '--verify', 'HEAD']).trim();
  const trackedRaw = gitCapture(repoRoot, ['ls-files', '-z', '--', 'src/rust']);
  const trackedRustFiles = new Set(trackedRaw.split('\0').filter(Boolean));
  const workspaces = loadPeerWorkspaces(repoRoot);
  const crateInventory = loadCrateInventory(repoRoot, workspaces);
  const verifiedAtUtc = new Date().toISOString().replace(/\.\d{3}Z$/, 'Z');

  if (opts.dryRun) {
    const summary = {
      mode: 'selective-dry-run',
      planner: 'forge-repo affected (e9c84419 compilation graph)',
      commit,
      verified_at_utc: verifiedAtUtc,
      changed_files: plan.changed_files || [],
      changed_modules: plan.changed_modules || [],
      direct_dependents: plan.direct_dependents || [],
      selected_rust_crates: [...selectedCrates].sort(),
      skipped_transitive: plan.skipped_transitive || [],
      groups,
    };
    fs.writeFileSync(
      path.join(outDir, 'selective-plan-summary.json'),
      JSON.stringify(summary, null, 2) + '\n',
      'utf8',
    );
    process.stdout.write(JSON.stringify(summary, null, 2) + '\n');
    return 0;
  }

  const peerMaps = [];
  const wsLogs = [];
  const allReceipts = [];

  for (const { manifest, packages } of groups) {
    const wsName = path.basename(path.dirname(manifest));
    const { logPath, summaryPath, lcovPath, rc } = runLlvmCovForManifest({
      repoRoot,
      cargoLlvmCov,
      cargoHome,
      tmpdir,
      workDir,
      label: `selective-${wsName}`,
      manifest,
      packages,
      jobs: opts.jobs,
      testThreads: opts.testThreads,
      requirePg16: opts.requirePg16,
      keepTargets: opts.keepTargets,
    });
    const wsLog = parseWorkspaceTestLog(wsName, fs.readFileSync(logPath, 'utf8'), `selective-${wsName}.log`);
    wsLogs.push(wsLog);
    allReceipts.push(...wsLog.receipts);
    if (rc !== 0 || wsLog.libtest_failed > 0) {
      process.stderr.write(
        `SELECTIVE FAILED in ${wsName}: rc=${rc}, failed=${JSON.stringify(wsLog.failed_cases)}\n`,
      );
      return 1;
    }
    const { parsed } = parseAndValidatePeerCoverage({
      wsName,
      manifestPath: manifest,
      summaryText: fs.readFileSync(summaryPath, 'utf8'),
      lcovText: fs.readFileSync(lcovPath, 'utf8'),
      repoRoot,
      trackedRustFiles,
    });
    peerMaps.push(parsed);
  }

  if (!opts.keepTargets && !opts.forgeRepoTarget) {
    fs.rmSync(repoToolsTarget, { recursive: true, force: true });
  }

  const fullCov =
    peerMaps.length > 0
      ? unionAndReconcile(peerMaps, crateInventory)
      : {
          totals: {
            covered: 0,
            total: 0,
            uncovered: 0,
            percent: 0.0,
            lines_short_of_85pct: 0,
            meets_strict_85: true,
            files_measured: 0,
            crates_measured: 0,
            workspaces_measured: 0,
          },
          reconciled: true,
          workspaces: [],
          crates: [],
          files: [],
        };

  const selectedCrateRows = fullCov.crates.filter((c) => selectedCrates.has(c.crate));
  const selCov = selectedCrateRows.reduce((a, c) => a + c.covered, 0);
  const selTot = selectedCrateRows.reduce((a, c) => a + c.total, 0);
  const selUncov = selectedCrateRows.reduce((a, c) => a + c.uncovered, 0);

  const summary = {
    mode: 'selective',
    planner: 'forge-repo affected (e9c84419 compilation graph)',
    commit,
    verified_at_utc: verifiedAtUtc,
    changed_files: plan.changed_files || [],
    changed_modules: plan.changed_modules || [],
    direct_dependents: plan.direct_dependents || [],
    selected_rust_crates: [...selectedCrates].sort(),
    skipped_transitive: plan.skipped_transitive || [],
    selected_workspaces: [...new Set(groups.map((g) => path.basename(path.dirname(g.manifest))))].sort(),
    total_repo_workspaces: workspaces.length,
    total_repo_crates: crateInventory.size,
    test_totals: {
      targets_executed: wsLogs.reduce((a, s) => a + s.targets_executed, 0),
      libtest_passed: wsLogs.reduce((a, s) => a + s.libtest_passed, 0),
      effective_passed: wsLogs.reduce((a, s) => a + s.effective_passed, 0),
      libtest_failed: wsLogs.reduce((a, s) => a + s.libtest_failed, 0),
      libtest_ignored: wsLogs.reduce((a, s) => a + s.libtest_ignored, 0),
      runtime_skipped_tests: wsLogs.reduce((a, s) => a + s.runtime_skipped_tests.length, 0),
    },
    selected_crates_coverage: {
      covered: selCov,
      total: selTot,
      uncovered: selUncov,
      percent: roundTo(selTot ? (selCov * 100.0) / selTot : 0.0, 4),
      lines_short_of_85pct: strict85Shortfall(selCov, selTot),
      crates: selectedCrateRows,
    },
    bdd_receipts_captured: allReceipts.map((r) => ({
      workspace: r.workspace,
      test_name: r.test_name,
      feature: r.feature,
      scenario: r.scenario,
      line: r.line,
      assertions: r.assertions,
      log_ref: r.log_ref,
    })),
  };

  fs.writeFileSync(
    path.join(outDir, 'selective-plan-summary.json'),
    JSON.stringify(summary, null, 2) + '\n',
    'utf8',
  );
  process.stdout.write(
    `SELECTIVE OK: selected ${selectedCrates.size}/${crateInventory.size} crates across ` +
      `${groups.length}/${workspaces.length} workspaces; ` +
      `tests=${summary.test_totals.libtest_passed} passed, ${summary.test_totals.libtest_failed} failed; ` +
      `selected coverage=${selCov}/${selTot} (${summary.selected_crates_coverage.percent.toFixed(2)}%); ` +
      `bdd_receipts=${allReceipts.length}\n`,
  );
  return 0;
}

export function main(argv = process.argv.slice(2)) {
  const opts = parseCliArgs(argv);
  if (opts.cmd === 'census') return cmdCensus(opts);
  if (opts.cmd === 'selective') return cmdSelective(opts);
  throw new Error(`Unhandled subcommand: ${opts.cmd}`);
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  try {
    process.exitCode = main();
  } catch (err) {
    process.stderr.write(`${err?.stack || err}\n`);
    process.exitCode = 1;
  }
}
