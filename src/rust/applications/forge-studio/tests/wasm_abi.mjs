// Drive the packaged Studio module through the same public frame ABI as its worker.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const { instance } = await WebAssembly.instantiate(await readFile(process.argv[2]), {});
const wasm = instance.exports;
assert.equal(wasm.abi_version(), 19);
assert.equal(wasm.reserve_input(0), 0);
assert.equal(wasm.reserve_input(8 * 1024 * 1024 + 1), 0);

function dispatch(event) {
  const input = new TextEncoder().encode(JSON.stringify({ now_ms: 100, event }));
  const ptr = wasm.reserve_input(input.length);
  assert.ok(ptr > 0);
  new Uint8Array(wasm.memory.buffer, ptr, input.length).set(input);
  assert.equal(wasm.dispatch_input(), 1);
  const output = new Uint8Array(wasm.memory.buffer, wasm.output_ptr(), wasm.output_len()).slice();
  wasm.release_output();
  assert.equal(wasm.output_len(), 0);
  return JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(output));
}

const [resume] = dispatch({ kind: 'resume' }).effects;
assert.equal(resume.kind, 'resume');
assert.deepEqual(dispatch({ kind: 'paired', request_id: 'stale' }).effects, []);
const [list] = dispatch({ kind: 'paired', request_id: resume.request_id }).effects;
assert.equal(list.kind, 'game_project_list');
const project = { node: 'lab', project: 'sample', revision: 'a'.repeat(40), profiles: ['web'] };
const ready = dispatch({ kind: 'game_projects_listed', request_id: list.request_id, projects: [project] });
assert.equal(ready.view.inputs.find(b => b.id === 'studio-revision').value, project.revision);
dispatch({ kind: 'set_revision', value: 'short' });
const refused = dispatch({ kind: 'submit_build', idempotency_key: 'sample-1' });
assert.deepEqual(refused.effects, []);
assert.equal(refused.view.texts.find(b => b.id === 'studio-status').text, 'Enter the full 40-character commit revision.');
dispatch({ kind: 'set_revision', value: project.revision });
const submit = dispatch({ kind: 'submit_build', idempotency_key: 'sample-2' });
assert.equal(submit.effects[0].kind, 'game_build_submit');
assert.equal(submit.effects[0].profile, 'web');
assert.equal(submit.checkpoint.intent.key, 'sample-2');
console.log('Studio WASM passed ABI framing, correlated project selection, invalid input refusal, and typed build submission.');
