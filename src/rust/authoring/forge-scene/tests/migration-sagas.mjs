// Run the three migration features and publish a complete set of commit-bound receipts.
import assert from 'node:assert/strict';
import {execFileSync, spawnSync} from 'node:child_process';
import {readFileSync} from 'node:fs';

const git = (...args) => execFileSync('git', args, {encoding: 'utf8'}).trimEnd();
const root = git('rev-parse', '--show-toplevel');
process.chdir(root);
const commit = git('rev-parse', 'HEAD');
const dirty = () => Boolean(git('status', '--porcelain', '--untracked-files=normal'));
const startedDirty = dirty();
const suites = [
  {
    name: 'standalone_web_dispatch',
    workspace: 'applications', package: 'forge-portal-web', target: 'bdd_standalone_web',
    args: ['--features', 'host,build-assets', '--test', 'bdd_standalone_web'],
  },
  {
    name: 'second_game_replay',
    workspace: 'game', package: 'forge-playtest-web', target: 'lib',
    args: ['--lib', 'second_game_saga'],
  },
  {
    name: 'studio_signed_preview',
    workspace: 'applications', package: 'forge-studio', target: 'forge-studio',
    args: ['--features', 'server,build-assets,test-doubles', '--bin', 'forge-studio',
           'signed_preview::studio_signed_preview'],
  },
];

const receipts = [];
for (const suite of suites) {
  const path = `src/rust/authoring/forge-scene/features/saga_${suite.name}.feature`;
  const lines = readFileSync(path, 'utf8').split(/\r?\n/);
  const title = lines.find(line => line.startsWith('Feature: ')).slice('Feature: '.length);
  const scenarios = new Set(lines.map(line => line.trim())
    .filter(line => line.startsWith('Scenario: ')).map(line => line.slice('Scenario: '.length)));
  assert.equal(scenarios.size, 4, path);

  const args = ['test', '--manifest-path', `src/rust/${suite.workspace}/Cargo.toml`,
    '--offline', '--locked', '-p', suite.package, ...suite.args, '--', '--nocapture'];
  const run = spawnSync('cargo', args, {
    env: {...process.env, FORGE_SCENE_BDD_EVIDENCE: '1'}, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024,
  });
  if (run.error) throw run.error;
  if (run.status !== 0) {
    process.stderr.write(run.stdout + run.stderr);
    throw new Error(`${suite.package} tests failed (${run.signal ?? run.status})`);
  }
  for (const line of run.stderr.split(/\r?\n/).filter(line => line.startsWith('FORGE_BDD '))) {
    const row = JSON.parse(line.slice('FORGE_BDD '.length));
    assert.equal(row.feature, title);
    assert.equal(lines[row.line - 1]?.trim(), `Scenario: ${row.scenario}`);
    assert.ok(scenarios.delete(row.scenario), `unexpected or duplicate scenario: ${row.scenario}`);
    assert.ok(row.test && row.assertions?.length, `missing assertions: ${row.scenario}`);
    receipts.push({...row, commit, feature_path: path, package: suite.package, test_target: suite.target});
  }
  assert.equal(scenarios.size, 0, `missing receipts: ${[...scenarios].join(', ')}`);
}
assert.equal(git('rev-parse', 'HEAD'), commit, 'checkout changed during the run');
const dirty_tree = startedDirty || dirty();
for (const receipt of receipts) console.log('FORGE_BDD', JSON.stringify({...receipt, dirty_tree}));
