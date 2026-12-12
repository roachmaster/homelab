// Run with: node --test tests/reap-job-targets.test.cjs
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const script = fs.readFileSync(path.join(__dirname, '../files/reap-job-targets.cjs'), 'utf8');
const tag = 'Signature: 8a477f597d28d172789f06886806bc55\n' +
    '# This file is a cache directory tag created by cargo.\n';

test('reaps quiescent Cargo targets under tmp and preserves active trees and caches', t => {
    const fixture = fs.mkdtempSync(path.join(os.tmpdir(), 'forge-tmp-gc-'));
    t.after(() => fs.rmSync(fixture, { recursive: true, force: true }));
    const tmp = path.join(fixture, 'tmp');
    function cargoTarget(relative) {
        const directory = path.join(fixture, relative);
        fs.mkdirSync(directory, { recursive: true });
        fs.writeFileSync(path.join(directory, 'CACHEDIR.TAG'), tag);
        fs.writeFileSync(path.join(directory, '.rustc_info.json'), '{}');
        return directory;
    }
    const stale = cargoTarget('tmp/target-job-123');
    const nested = cargoTarget('tmp/job-456/custom-output');
    const active = cargoTarget('tmp/target-active');
    const registry = cargoTarget('coverage/cargo/registry/src/target-example');
    const tmpRegistry = cargoTarget('tmp/cargo/registry/src/target-example');
    const unrelated = path.join(tmp, 'target-unrelated');
    fs.mkdirSync(unrelated);
    fs.symlinkSync(registry, path.join(tmp, 'target-link'));
    const fakeNow = Date.now() + 3000;
    const recent = new Date(fakeNow - 500);
    fs.utimesSync(path.join(active, '.rustc_info.json'), recent, recent);
    function run(mode) {
        return execFileSync(process.execPath, [
            '-e', `Date.now = () => ${fakeNow};\n${script}`, tmp, '1', mode,
        ], { encoding: 'utf8' });
    }
    assert.match(run('--dry-run'), /target-job-123/);
    assert.ok(fs.existsSync(stale));
    assert.match(run('--enforce'), /custom-output/);
    assert.ok(!fs.existsSync(stale));
    assert.ok(!fs.existsSync(nested));
    for (const survivor of [active, registry, tmpRegistry, unrelated, path.join(tmp, 'target-link')]) {
        assert.ok(fs.existsSync(survivor), survivor);
    }
});
