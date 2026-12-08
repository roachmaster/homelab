// Compare the shipping title to the output of the pre-extraction Rust producer.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';

export const source = '7840ace7a3833da97c4f57f9d7eb4eacc266759d';
const fixture = new URL('./fixtures/pre-split-wire.json', import.meta.url);
const hash = (...bytes) => bytes.reduce((digest, part) => digest.update(part), createHash('sha256')).digest('hex');
const views = [
  ['snapshot', 'FGS1', 10284],
  ['trace', 'FGT1', 8216],
  ['pose_snapshot', 'FGP1', 32],
  ['collision_snapshot', 'FGC1', 5216],
];

function bytesAt(w, pointer, length) {
  assert.ok(pointer > 0 && length > 0 && pointer + length <= w.memory.buffer.byteLength);
  return Buffer.from(new Uint8Array(w.memory.buffer, pointer, length));
}

function live(w) {
  return views.map(([name, magic, length]) => {
    assert.equal(w['forge_playtest_' + name + '_len'](), length);
    const bytes = bytesAt(w, w['forge_playtest_' + name](), length);
    assert.equal(bytes.toString('ascii', 0, 4), magic);
    return bytes;
  });
}

function upload(w, pointer, bytes) {
  assert.ok(pointer > 0 && pointer + bytes.length <= w.memory.buffer.byteLength);
  new Uint8Array(w.memory.buffer, pointer, bytes.length).set(bytes);
}

async function levelAssets() {
  const read = async name => JSON.parse(await readFile(new URL('../assets/' + name, import.meta.url)));
  const art = await read('art/room-one-scout.json');
  const timing = Object.fromEntries(['idle', 'walk', 'jump', 'crouch'].map(
    name => [name, art.clips[name].map(frame => frame.duration_ms)]));
  const room = Buffer.from(JSON.stringify({
    ...await read('levels/room-one.json'), timing,
    collider: {left: -10240, top: -53248, right: 18432, bottom: 0},
  }));
  const manifest = Buffer.from(JSON.stringify({version: 1, entries: {'room-one': {
    kind: 'level', path: 'levels/room-one.json', dependencies: [],
    optional_dependencies: ['scout-atlas'], sha256: hash(room),
  }}}));
  return [manifest, room];
}

async function witness(modulePath, golden) {
  const module = await WebAssembly.compile(await readFile(modulePath));
  const game = () => new WebAssembly.Instance(module, {}).exports;
  const w = game();
  const assets = await levelAssets();
  const activate = (slot, request) => {
    const bytes = assets[slot];
    upload(w, w.forge_playtest_asset_reserve(slot, bytes.length), bytes);
    assert.equal(w.forge_playtest_asset_accept(slot, request), 1);
  };
  activate(0, 0);
  activate(1, w.forge_playtest_level_request(1));
  w.forge_playtest_step();
  const frames = [];
  const livePoses = [];
  for (let tick = 0; tick <= 120; tick++) {
    if (tick > 0) {
      if (tick === 1 || tick === 75) w.forge_playtest_input(3, 1);
      if (tick === 53 || tick === 120) w.forge_playtest_input(3, 0);
      if (tick === 30 || tick === 76) {
        w.forge_playtest_input(4, 1);
        w.forge_playtest_input(4, 0);
      }
      w.forge_playtest_step();
    }
    const bytes = live(w);
    assert.equal(bytes[0].readUInt32LE(20), tick);
    frames.push(hash(...bytes));
    if (golden) assert.equal(frames[tick], golden.frames[tick], 'live wire bytes at tick ' + tick);
    livePoses.push([bytes[0], bytes[2]]);
  }
  const journal = bytesAt(w, w.forge_playtest_replay(), w.forge_playtest_replay_len()).toString('utf8');
  if (golden) assert.equal(journal, golden.journal, 'recorded journal bytes');
  // Always replay the historical journal on a fresh module when checking a candidate.
  const archive = Buffer.from(golden?.journal ?? journal);
  const replay = game();
  upload(replay, replay.forge_playtest_replay_reserve(archive.length), archive);
  assert.equal(replay.forge_playtest_replay_prepare(), 1);
  const requests = [];
  for (const [slot, bytes] of assets.entries()) {
    const request = bytesAt(replay, replay.forge_playtest_replay_archive_read(), 44);
    assert.equal(request.toString('ascii', 0, 4), 'FGR1');
    assert.equal(request.readUInt32LE(8), slot);
    assert.equal(request.subarray(12).toString('hex'), hash(assets[0]));
    requests.push(request.toString('hex'));
    upload(replay, replay.forge_playtest_asset_reserve(slot, bytes.length), bytes);
    assert.equal(replay.forge_playtest_replay_archive_accept(request.readUInt32LE(4)), 1);
  }
  assert.equal(replay.forge_playtest_replay_archive_read(), 0);
  assert.equal(replay.forge_playtest_replay_finish(), 1);
  assert.equal(replay.forge_playtest_replay_restart(), 1);
  for (const [tick, [snapshot, pose]] of livePoses.entries()) {
    assert.equal(replay.forge_playtest_replay_done(), 0);
    assert.equal(replay.forge_playtest_replay_step(1), 1);
    assert.deepEqual(bytesAt(replay, replay.forge_playtest_replay_snapshot(), snapshot.length), snapshot, 'replayed state at tick ' + tick);
    assert.deepEqual(bytesAt(replay, replay.forge_playtest_replay_pose(), pose.length), pose, 'replayed pose at tick ' + tick);
  }
  assert.equal(replay.forge_playtest_replay_done(), 1);
  return {source, assetDigests: assets.map(bytes => hash(bytes)), wire: views.map(v => v[1]), requests, journal, frames};
}

export async function checkWireParity(modulePath) {
  const golden = JSON.parse(await readFile(fixture));
  assert.deepEqual(await witness(modulePath, golden), golden);
  console.log('Pre-split wire parity: all five formats, 121 live frames and historical replay through tick 120 passed.');
}

if (process.argv[2] === '--capture') {
  console.log(JSON.stringify(await witness(process.argv[3]), null, 2));
}
