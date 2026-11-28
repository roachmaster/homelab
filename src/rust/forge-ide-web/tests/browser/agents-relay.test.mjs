// Controlled runner-fixture contracts, not actual browser/WASM or production evidence.
import test from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { startAgentsRelay } from './agents-relay.mjs';

async function relayFixture(t) {
  const relay = await startAgentsRelay();
  t.after(() => relay.close());
  const token = await readFile(relay.tokenFile, 'utf8');
  let sequence = 0;
  async function post(kind, fields, headers = {}) {
    const request_id = 'verification-fixture-' + ++sequence;
    const response = await fetch('http://' + relay.endpoint + '/v1/dispatch', {
      method: 'POST', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json',
        'Forge-Request-Id': request_id, 'Forge-Envelope-Version': '1', 'Forge-Contract-Version': '1', 'Forge-Delivery-Version': '1',
        'Forge-Destination': 'ide.' + kind.replaceAll('_', '.'), ...headers },
      body: JSON.stringify({ kind, request_id, project_alias: 'workspace', ...fields }),
    });
    return { status: response.status, body: await response.json(), request_id };
  }
  return { relay, post };
}

test('delivery stays source-bound, changes completed-root scope and does not invent manual-source tasks', async t => {
  const { relay, post } = await relayFixture(t);
  const taskId = relay.addPlan('completed', 'Delivery fixture');
  relay.setDelivery(taskId, 'running');
  const active = await post('work_list', { status_filter: 'active', limit: 20, cursor: null });
  assert.equal(active.status, 200);
  const root = active.body.event.tasks.find(task => task.task_id === taskId);
  assert.equal(root.status, 'completed');
  assert.equal(root.delivery.verification.status, 'running');
  assert.equal(root.delivery.commit_sha, 'f'.repeat(40));
  assert.equal(root.delivery.repair.max_rounds, 20);
  relay.setDelivery(taskId, 'deployed');
  const history = await post('work_list', { status_filter: 'history', limit: 20, cursor: null });
  const delivered = history.body.event.tasks.find(task => task.task_id === taskId);
  assert.equal(delivered.delivery.release.receipt_sha256, 'e'.repeat(64));
  const count = relay.taskCount;
  relay.setProjectDelivery('deployed');
  const catalog = await post('work_catalog', {});
  assert.equal(catalog.body.event.projects[0].delivery.source_kind, 'observed');
  assert.equal(relay.taskCount, count);
});

async function implementationFixture(t) {
  const { relay, post } = await relayFixture(t);
  const submitted = await post('work_submit', { base_revision: 'a'.repeat(40), mode: 'implement',
    agent_profile: 'agy-primary', prompt: 'Owned verification retry fixture',
    acceptance_criteria: 'Preserve the finished author', idempotency_key: 'fixture-assignment' });
  assert.equal(submitted.status, 202);
  const task_id = submitted.body.event.task_id;
  await post('work_get', { task_id });
  await post('work_events', { task_id });
  await post('work_events', { task_id });
  const before = relay.requireVerificationRetry(task_id);
  const request = { task_id, expected_revision: before.revision, review_id: before.review.review_id,
    decision: 'retry_infrastructure', agent_profile: 'agy-primary',
    note: 'Retry verification only; retain the finished author and spent rounds.',
    findings: [], verified_finding_ids: [], idempotency_key: 'fixture-verification-retry' };
  return { relay, post, before, request };
}

test('organized lists filter before pagination and expose truthful scope counts', async t => {
  const { relay, post } = await relayFixture(t);
  const queued = await post('work_submit', { base_revision: 'a'.repeat(40), mode: 'review',
    agent_profile: 'agy-primary', prompt: 'Current background work', acceptance_criteria: '', idempotency_key: 'scope-current' });
  const completed = relay.addPlan('completed', 'Historical source result');
  const attention = relay.addPlan('awaiting_review', 'Latest owner decision');
  const active = await post('work_list', { status_filter: 'active', limit: 1 });
  assert.equal(active.body.event.tasks[0].task_id, queued.body.event.task_id);
  assert.deepEqual(active.body.event.scope_counts, { active: 1, attention: 2, history: 1, all: 4 });
  assert.equal(active.body.event.next_cursor, null);
  const first = await post('work_list', { status_filter: 'attention', limit: 1 });
  assert.equal(first.body.event.tasks[0].task_id, attention);
  assert.equal(first.body.event.tasks[0].status, 'awaiting_review');
  assert.equal(first.body.event.next_cursor, attention);
  const next = await post('work_list', { status_filter: 'attention', limit: 1, cursor: first.body.event.next_cursor });
  assert.equal(next.body.event.tasks[0].task_id, '11111111-1111-4111-8111-111111111111');
  const history = await post('work_list', { status_filter: 'history' });
  assert.equal(history.body.event.tasks[0].task_id, completed);
  const legacy = await post('work_list', { status_filter: 'completed' });
  assert.equal(legacy.body.event.tasks[0].task_id, completed);
  assert.equal(legacy.body.event.scope_counts, undefined);
});

test('triage corpus separates authoritative scope, event allowance, revisions and worker readiness', async t => {
  const { relay, post } = await relayFixture(t);
  relay.enableExternal();
  const corpus = relay.seedTriage();
  const active = (await post('work_list', { status_filter: 'active', limit: 20 })).body.event;
  const attention = (await post('work_list', { status_filter: 'attention', limit: 20 })).body.event;
  const activeIds = active.tasks.map(task => task.task_id);
  const attentionIds = attention.tasks.map(task => task.task_id);
  assert(activeIds.includes(corpus.automatic));
  assert(activeIds.includes(corpus.boundary), 'an open final retry does not manufacture an escalation');
  assert(!activeIds.includes(corpus.escalation));
  assert(attentionIds.includes(corpus.escalation));
  assert(attentionIds.includes(corpus.earlyEscalation), 'workflow escalation does not wait for a full retry counter');
  assert(!attentionIds.includes(corpus.automatic));
  assert(!attentionIds.includes(corpus.boundary));
  const automatic = (await post('work_get', { task_id: corpus.automatic })).body.event.task;
  assert.equal(automatic.workflow.phase, 'plan_revision');
  assert.equal(automatic.retry_event.used, 1);
  assert.equal(automatic.workflow.plan_revisions, 7);
  assert.equal(automatic.prompt, corpus.prompt);
  assert.equal(automatic.title.length, 128, 'fixture retains the backend-bounded title and the full assignment');
  const escalated = (await post('work_get', { task_id: corpus.escalation })).body.event.task;
  assert.equal(escalated.status, 'cancelled');
  assert.equal(escalated.workflow.phase, 'escalated');
  const muse = (await post('work_get', { task_id: corpus.muse })).body.event.task;
  assert.equal(muse.workflow.kind, 'external_database');
  assert.equal(muse.attempt, null);
  assert.equal(muse.external_result.provider, 'muse-db');
  const manual = (await post('work_get', { task_id: corpus.manual })).body.event.task;
  assert.equal(manual.mode, 'plan');
  assert.equal(manual.workflow_required, false);
  assert.equal(manual.workflow, null);
  assert.equal(manual.attempt.phase, 'stopped');
  assert.equal(manual.result.attempt_id, manual.attempt.attempt_id);
  const delivery = (await post('work_get', { task_id: corpus.delivery })).body.event.task;
  assert.equal(delivery.workflow.phase, 'completed');
  assert.equal(delivery.delivery.verification.status, 'queued');
  assert.equal((await post('work_catalog', {})).body.event.worker_status, 'ready');
  assert(relay.calls.every(kind => ['work_list', 'work_get', 'work_catalog'].includes(kind)));
});

test('triage read failures are consumed once, leave tasks intact, and do not mutate assignments', async t => {
  const { relay, post } = await relayFixture(t);
  const corpus = relay.seedTriage();
  const before = relay.reviewSnapshot(corpus.automatic);
  relay.faults.denyNextGet = corpus.automatic;
  const failed = await post('work_get', { task_id: corpus.automatic });
  assert.equal(failed.status, 503);
  assert.equal(failed.body.event.code, 'unavailable');
  assert.equal(failed.body.event.request_id, failed.request_id);
  const recovered = await post('work_get', { task_id: corpus.automatic });
  assert.equal(recovered.status, 200);
  assert.deepEqual(recovered.body.event.task, before);
  relay.faults.denyNextList = true;
  assert.equal((await post('work_list', { status_filter: 'active' })).status, 503);
  assert.equal((await post('work_list', { status_filter: 'active' })).status, 200);
  assert.deepEqual(relay.reviewSnapshot(corpus.automatic), before);
  assert(relay.calls.every(kind => ['work_get', 'work_list'].includes(kind)));
});

test('verification retry returns a new review and exposes it without creating another author', async t => {
  const { relay, post, before, request } = await implementationFixture(t);
  const tasks = relay.taskCount;
  const submissions = relay.calls.filter(kind => kind === 'work_submit').length;
  const retried = await post('work_review_decide', request);
  assert.equal(retried.status, 202);
  assert.equal(retried.body.protocol_version, 1);
  const ack = retried.body.event;
  assert.equal(ack.kind, 'work_review_decided');
  assert.equal(ack.request_id, retried.request_id);
  assert.equal(ack.project_alias, before.project_alias);
  assert.equal(ack.task_id, before.task_id);
  assert.equal(ack.base_revision, before.revision);
  assert.equal(ack.revision, before.revision + 1);
  assert.equal(ack.status, 'awaiting_review');
  assert.notEqual(ack.review_id, before.review.review_id);
  assert.match(ack.review_id, /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/);
  const opened = await post('work_get', { task_id: before.task_id });
  assert.equal(opened.body.event.task.review.review_id, ack.review_id);
  assert.equal(opened.body.event.task.revision, ack.revision);
  assert.equal(opened.body.event.task.attempt.attempt_id, before.attempt.attempt_id);
  assert.equal(opened.body.event.task.review.source_attempt_id, before.review.source_attempt_id);
  assert.equal(opened.body.event.task.review.round, before.review.round);
  assert.equal(opened.body.event.task.agent_profile, before.agent_profile);
  assert.equal(opened.body.event.task.mode, before.mode);
  const replay = await post('work_review_decide', request);
  assert.equal(replay.status, 202);
  assert.deepEqual(replay.body.event, { ...ack, request_id: replay.request_id });
  assert.equal(relay.verificationRetries.length, 1);
  assert.equal(relay.taskCount, tasks);
  assert.equal(relay.calls.filter(kind => kind === 'work_submit').length, submissions);
  const conflict = await post('work_review_decide', { ...request, note: 'A changed frozen intent' });
  assert.equal(conflict.status, 409);
  assert.equal(conflict.body.event.code, 'idempotency_conflict');
  assert.equal(relay.verificationRetries.length, 1);
});

test('verification retry keeps request correlation, project, revision and review guards', async t => {
  const { relay, post, before, request } = await implementationFixture(t);
  const tasks = relay.taskCount;
  for (const [changed, status] of [
    [{ project_alias: 'foreign' }, 403],
    [{ expected_revision: before.revision + 1 }, 409],
    [{ review_id: randomUUID() }, 409],
    [{ note: ' ' }, 400],
    [{ findings: [{ finding_id: 'unrelated' }] }, 400],
  ]) {
    assert.equal((await post('work_review_decide', { ...request, ...changed })).status, status);
    assert.equal(relay.verificationRetries.length, 0);
    assert.deepEqual(relay.reviewSnapshot(before.task_id), before);
  }
  for (const headers of [
    { 'Forge-Request-Id': 'foreign-request' },
    { 'Forge-Destination': 'ide.work.resume' },
  ]) {
    assert.equal((await post('work_review_decide', request, headers)).status, 503);
    assert.equal(relay.verificationRetries.length, 0);
  }
  assert.equal(relay.taskCount, tasks);
  assert.deepEqual(relay.reviewSnapshot(before.task_id), before);
});

test('history page denial survives watermark and other-task reads, then retries the same cursor', async t => {
  const { relay, post } = await relayFixture(t);
  const task_id = relay.addHistory();
  const otherTask = relay.addHistory();
  relay.faults.denyNextEvents = { task_id, after_sequence: 50 };
  const watermark = await post('work_events', { task_id, after_sequence: 61, limit: 50 });
  assert.equal(watermark.status, 200);
  assert.deepEqual(watermark.body.event.events, []);
  assert.equal(watermark.body.event.next_sequence, 61);
  const unrelated = await post('work_events', { task_id: otherTask, after_sequence: 50, limit: 50 });
  assert.equal(unrelated.status, 200);
  assert.deepEqual(unrelated.body.event.events.map(event => event.sequence), Array.from({ length: 11 }, (_, i) => i + 51));
  assert.deepEqual(relay.faults.denyNextEvents, { task_id, after_sequence: 50 });
  const denied = await post('work_events', { task_id, after_sequence: 50, limit: 50 });
  assert.equal(denied.status, 503);
  assert.equal(denied.body.event.kind, 'work_failed');
  assert.equal(denied.body.event.code, 'unavailable');
  assert.equal(denied.body.event.request_id, denied.request_id);
  assert.equal(relay.faults.denyNextEvents, null);
  const retry = await post('work_events', { task_id, after_sequence: 50, limit: 50 });
  assert.equal(retry.status, 200);
  assert.equal(retry.body.event.request_id, retry.request_id);
  assert.equal(retry.body.event.task_id, task_id);
  assert.equal(retry.body.event.next_sequence, 61);
  assert.deepEqual(retry.body.event.events.map(event => event.sequence), Array.from({ length: 11 }, (_, i) => i + 51));
  assert.deepEqual(relay.eventReads, [
    { request_id: watermark.request_id, task_id, after_sequence: 61, denied: false },
    { request_id: unrelated.request_id, task_id: otherTask, after_sequence: 50, denied: false },
    { request_id: denied.request_id, task_id, after_sequence: 50, denied: true },
    { request_id: retry.request_id, task_id, after_sequence: 50, denied: false },
  ]);
});

test('defect browser fixture preserves metadata, discovery links and kind-scoped paging', async t => {
  const { relay, post } = await relayFixture(t);
  relay.enableExternal();
  const corpus = relay.seedTriage();
  const defectId = relay.seedDefects(corpus.automatic);
  const defects = (await post('work_list', { status_filter: 'active', task_kind_filter: 'defect', limit: 1 })).body.event;
  assert.equal(defects.tasks.length, 1);
  assert.equal(defects.tasks[0].task_id, defectId);
  assert.equal(defects.tasks[0].task_kind, 'defect');
  assert.equal(defects.tasks[0].defect.severity, 'high');
  assert.equal(defects.next_cursor, null);
  assert.equal(defects.scope_counts.active, 1);
  const features = (await post('work_list', { status_filter: 'active', task_kind_filter: 'feature', limit: 20 })).body.event;
  assert(!features.tasks.some(task => task.task_id === defectId));
  const discovering = (await post('work_get', { task_id: corpus.automatic })).body.event.task;
  assert.deepEqual(discovering.filed_defects.map(link => link.task_id), [defectId]);
});

test('author options are catalog opt-in and each submit binds its selected native policy', async t => {
  const { relay, post } = await relayFixture(t);
  relay.enableAutonomy();
  relay.enableAuthorOptions();
  const legacy = await post('work_catalog', {});
  assert.equal(legacy.status, 200);
  assert.equal(legacy.body.event.projects[0].workflow.author_profile, 'grok-primary');
  assert.equal(legacy.body.event.projects[0].workflow_options, undefined);
  const catalog = await post('work_catalog', { workflow_options_version: 1 });
  assert.equal(catalog.status, 200);
  const option = catalog.body.event.projects[0].workflow_options[0];
  assert.equal(option.author_profile, 'agy-primary');
  const input = {
    base_revision: 'a'.repeat(40), mode: 'plan', agent_profile: option.author_profile,
    prompt: 'Owned explicit author fixture', acceptance_criteria: 'Use the selected policy',
    idempotency_key: randomUUID(), workflow_policy_digest: option.policy_digest,
    workflow_policy_id: option.policy_id, auto_repair: false
  };
  assert.equal((await post('work_submit', { ...input, workflow_policy_id: catalog.body.event.projects[0].workflow.policy_id })).status, 400);
  assert.equal(relay.workflowSubmissions.length, 0);
  assert.equal((await post('work_submit', input)).status, 202);
  assert.equal(relay.workflowSubmissions.length, 1);
  assert.equal(relay.workflowSubmissions[0].agent_profile, 'agy-primary');
  assert.equal(relay.workflowSubmissions[0].workflow_policy_id, option.policy_id);
  const defaultPolicy = catalog.body.event.projects[0].workflow;
  const grok = await post('work_submit', {
    ...input, idempotency_key: randomUUID(), agent_profile: defaultPolicy.author_profile,
    workflow_policy_id: defaultPolicy.policy_id, workflow_policy_digest: defaultPolicy.policy_digest,
  });
  assert.equal(grok.status, 202);
  const opened = await post('work_get', { task_id: grok.body.event.task_id });
  assert.equal(opened.body.event.task.workflow.author_profile, 'grok-primary');
  assert.equal(opened.body.event.task.workflow.policy_digest, defaultPolicy.policy_digest);
});
