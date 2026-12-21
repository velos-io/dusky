'use strict';

const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const vm = require('node:vm');

const html = readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board HTML includes its inline script');

function deferred() {
    let resolve;
    let reject;
    const promise = new Promise((res, rej) => {
        resolve = res;
        reject = rej;
    });
    return { promise, resolve, reject };
}

function jsonResponse(payload, status = 200) {
    return {
        ok: status >= 200 && status < 300,
        status,
        json: async () => payload,
    };
}

async function flushMicrotasks() {
    for (let i = 0; i < 10; i += 1) {
        await Promise.resolve();
    }
}

function makeElement(id) {
    const classes = new Set();
    const attrs = new Map();
    let textContent = '';
    const el = {
        id,
        get textContent() { return textContent; },
        set textContent(v) { textContent = v == null ? '' : String(v); },
        innerHTML: '',
        value: '',
        disabled: false,
        hidden: false,
        title: '',
        style: {},
        children: [],
        dataset: {},
        classList: {
            add: (...names) => names.forEach(n => classes.add(n)),
            remove: (...names) => names.forEach(n => classes.delete(n)),
            contains: name => classes.has(name),
            toggle: name => {
                if (classes.has(name)) {
                    classes.delete(name);
                    return false;
                }
                classes.add(name);
                return true;
            },
        },
        setAttribute: (k, v) => attrs.set(k, String(v)),
        getAttribute: k => attrs.get(k) ?? null,
        replaceChildren: (...nodes) => {
            el.children = nodes;
            if (nodes.length === 0) {
                el.textContent = '';
            }
        },
        append: (...nodes) => el.children.push(...nodes),
        appendChild: node => {
            el.children.push(node);
            return node;
        },
        querySelectorAll: () => [],
        querySelector: () => null,
        closest: () => null,
        addEventListener: () => {},
    };
    return el;
}

const elements = new Map();
function getEl(id) {
    if (!elements.has(id)) {
        elements.set(id, makeElement(id));
    }
    return elements.get(id);
}

const pendingRequests = [];
const sseInstances = [];

class FakeEventSource {
    constructor(url) {
        this.url = url;
        this.closed = false;
        this.listeners = new Map();
        this.onerror = null;
        sseInstances.push(this);
    }
    addEventListener(event, handler) {
        if (!this.listeners.has(event)) {
            this.listeners.set(event, []);
        }
        this.listeners.get(event).push(handler);
    }
    emit(event, data) {
        for (const handler of this.listeners.get(event) || []) {
            handler({ data: typeof data === 'string' ? data : JSON.stringify(data) });
        }
    }
    close() {
        this.closed = true;
    }
}

const documentStub = {
    body: makeElement('body'),
    documentElement: makeElement('html'),
    getElementById: getEl,
    createElement: tag => makeElement(tag),
    querySelectorAll: () => [],
    querySelector: () => null,
    addEventListener: () => {},
};

const sandbox = {
    console,
    setTimeout: () => 0,
    clearTimeout: () => {},
    setInterval: () => 0,
    clearInterval: () => {},
    encodeURIComponent,
    decodeURIComponent,
    Date,
    Math,
    JSON,
    Array,
    Object,
    String,
    Number,
    Boolean,
    RegExp,
    Error,
    Promise,
    Map,
    Set,
    Headers,
    URL,
    URLSearchParams,
    document: documentStub,
    EventSource: FakeEventSource,
    localStorage: {
        getItem: () => null,
        setItem: () => {},
        removeItem: () => {},
    },
    location: { origin: 'http://127.0.0.1:9025' },
    fetch: (url) => {
        const d = deferred();
        pendingRequests.push({ url, ...d });
        return d.promise;
    },
    navigator: { clipboard: { writeText: async () => {} } },
};
sandbox.window = sandbox;

vm.createContext(sandbox);
vm.runInContext(script, sandbox);

// Expose lexical inspector variables for assertions
vm.runInContext(
    `globalThis.__inspectorState = () => ({
        task: currentInspectorTask,
        logs: currentInspectorLogs,
        analytics: currentInspectorAnalytics,
        artifacts: currentInspectorArtifacts,
        phaseIndex: currentInspectorPhaseIndex,
        sessionId: inspectorSessionId,
        refreshSeq: inspectorRefreshSeq,
    });`,
    sandbox
);

function takeRequestsFor(code) {
    const prefix = '/api/tasks/' + encodeURIComponent(code) + '/';
    const matched = {};
    for (let i = pendingRequests.length - 1; i >= 0; i -= 1) {
        const req = pendingRequests[i];
        if (req.url.startsWith(prefix)) {
            const kind = req.url.slice(prefix.length);
            if (!matched[kind]) {
                matched[kind] = req;
                pendingRequests.splice(i, 1);
            }
        }
    }
    return matched;
}

(async () => {
    // 1. Open T1, verify clean loading state before any response settles
    sandbox.openLogInspector('T1');
    assert.equal(getEl('inspector-task-code').textContent, 'T1');
    assert.equal(getEl('kpi-runs').textContent, '0');
    assert.equal(getEl('kpi-phases').textContent, '0');
    assert.equal(getEl('kpi-status').textContent, '-');
    assert.match(getEl('inspector-phase-content').innerHTML, /Loading execution logs for T1/);
    assert.equal(getEl('inspector-artifacts').textContent, 'Loading task files…');

    const t1Session1 = takeRequestsFor('T1');
    assert.ok(t1Session1.artifacts && t1Session1.analytics && t1Session1.logs);
    const t1Sse = sseInstances[sseInstances.length - 1];

    // 2. Close T1, open T2, deliver T2 responses first, then deliver delayed T1 responses & SSE
    sandbox.closeLogInspector();
    assert.equal(sandbox.__inspectorState().task, null);

    sandbox.openLogInspector('T2');
    assert.equal(getEl('inspector-task-code').textContent, 'T2');
    assert.match(getEl('inspector-phase-content').innerHTML, /Loading execution logs for T2/);
    const t2Req = takeRequestsFor('T2');

    t2Req.artifacts.resolve(jsonResponse([{ path: 'requirement-spec.md', content: '# T2 Spec', modified_ms: 1700000000000 }]));
    t2Req.analytics.resolve(jsonResponse({
        task_code: 'T2',
        total_runs: 2,
        total_duration_ms: 4200,
        latest_status: 'completed',
        phase_timings: [{ phase: 'verify', duration_ms: 4200, verdict: 'PASS' }],
    }));
    t2Req.logs.resolve(jsonResponse([{
        id: 201,
        run_id: 'run-T2-1',
        task_code: 'T2',
        phase: 'verify',
        verdict: 'PASS',
        duration_ms: 4200,
        started_at: '2026-12-08T01:00:00Z',
        log_output: 'T2 VERIFY TRANSCRIPT',
    }]));
    await flushMicrotasks();

    assert.equal(getEl('inspector-task-code').textContent, 'T2');
    assert.equal(getEl('kpi-runs').textContent, '2');
    assert.equal(getEl('kpi-status').textContent, 'COMPLETED');
    assert.match(getEl('inspector-phase-content').innerHTML, /T2 VERIFY TRANSCRIPT/);
    assert.equal(sandbox.__inspectorState().logs[0].task_code, 'T2');
    assert.equal(sandbox.__inspectorState().analytics.task_code, 'T2');

    // Now deliver delayed T1 responses (success + failure) and a stale SSE event
    t1Session1.artifacts.reject(new Error('T1 delayed artifact error'));
    t1Session1.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 9,
        total_duration_ms: 99000,
        latest_status: 'failed',
        phase_timings: [{ phase: 'implement', duration_ms: 99000, verdict: 'FAIL' }],
    }));
    t1Session1.logs.resolve(jsonResponse([{
        id: 101,
        run_id: 'run-T1-9',
        task_code: 'T1',
        phase: 'implement',
        verdict: 'FAIL',
        duration_ms: 99000,
        started_at: '2026-12-08T00:00:00Z',
        log_output: 'T1 STALE TRANSCRIPT',
    }]));
    t1Sse.emit('phase_log', {
        id: 102,
        run_id: 'run-T1-9',
        task_code: 'T1',
        phase: 'review',
        verdict: 'FAIL',
        log_output: 'T1 STALE SSE',
    });
    await flushMicrotasks();

    // T2's heading, KPIs, logs, analytics, and artifacts must remain completely intact
    assert.equal(getEl('inspector-task-code').textContent, 'T2');
    assert.equal(getEl('kpi-runs').textContent, '2');
    assert.equal(getEl('kpi-status').textContent, 'COMPLETED');
    assert.match(getEl('inspector-phase-content').innerHTML, /T2 VERIFY TRANSCRIPT/);
    assert.doesNotMatch(getEl('inspector-phase-content').innerHTML, /T1 STALE/);
    assert.equal(sandbox.__inspectorState().logs.length, 1);
    assert.equal(sandbox.__inspectorState().logs[0].task_code, 'T2');
    assert.equal(sandbox.__inspectorState().analytics.task_code, 'T2');
    assert.equal(sandbox.__inspectorState().artifacts[0].content, '# T2 Spec');

    // 3. Direct switch T2 -> T1 (without closing first) clears T2 state immediately
    sandbox.openLogInspector('T1');
    assert.equal(getEl('inspector-task-code').textContent, 'T1');
    assert.equal(getEl('kpi-runs').textContent, '0');
    assert.equal(getEl('kpi-status').textContent, '-');
    assert.equal(sandbox.__inspectorState().logs.length, 0);
    assert.equal(sandbox.__inspectorState().analytics, null);
    assert.equal(sandbox.__inspectorState().artifacts.length, 0);
    assert.match(getEl('inspector-phase-content').innerHTML, /Loading execution logs for T1/);

    const t1Session2 = takeRequestsFor('T1');

    // 4. Close and reopen the SAME task T1 -> new session ignores earlier T1 session
    sandbox.closeLogInspector();
    sandbox.openLogInspector('T1');
    const t1Session3 = takeRequestsFor('T1');

    t1Session3.artifacts.resolve(jsonResponse([{ path: 'design.md', content: '# T1 Session 3', modified_ms: 1700000001000 }]));
    t1Session3.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 3,
        total_duration_ms: 1500,
        latest_status: 'running',
        phase_timings: [{ phase: 'design', duration_ms: 1500, verdict: 'PASS' }],
    }));
    t1Session3.logs.resolve(jsonResponse([{
        id: 301,
        run_id: 'run-T1-3',
        task_code: 'T1',
        phase: 'design',
        verdict: 'PASS',
        duration_ms: 1500,
        started_at: '2026-12-08T02:00:00Z',
        log_output: 'T1 SESSION 3 OUTPUT',
    }]));
    await flushMicrotasks();

    // Deliver delayed session 2 responses and errors for the same task T1
    t1Session2.artifacts.resolve(jsonResponse([{ path: 'old.md', content: '# Old Session 2', modified_ms: 1700000000000 }]));
    t1Session2.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 99,
        total_duration_ms: 99999,
        latest_status: 'failed',
        phase_timings: [],
    }));
    t1Session2.logs.reject(new Error('stale session 2 log failure'));
    await flushMicrotasks();

    assert.equal(getEl('kpi-runs').textContent, '3');
    assert.equal(getEl('kpi-status').textContent, 'RUNNING');
    assert.match(getEl('inspector-phase-content').innerHTML, /T1 SESSION 3 OUTPUT/);
    assert.equal(sandbox.__inspectorState().artifacts[0].content, '# T1 Session 3');

    // 5. Overlapping refreshes within the SAME session: newer refresh wins over delayed earlier refresh
    sandbox.refreshInspector();
    const overlap1 = takeRequestsFor('T1');
    sandbox.refreshInspector();
    const overlap2 = takeRequestsFor('T1');

    overlap2.artifacts.resolve(jsonResponse([{ path: 'latest.md', content: '# Latest Refresh', modified_ms: 1700000002000 }]));
    overlap2.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 4,
        total_duration_ms: 2100,
        latest_status: 'completed',
        phase_timings: [{ phase: 'review', duration_ms: 2100, verdict: 'PASS' }],
    }));
    overlap2.logs.resolve(jsonResponse([{
        id: 401,
        run_id: 'run-T1-4',
        task_code: 'T1',
        phase: 'review',
        verdict: 'PASS',
        duration_ms: 2100,
        started_at: '2026-12-08T03:00:00Z',
        log_output: 'LATEST REFRESH OUTPUT',
    }]));
    await flushMicrotasks();

    // Delayed earlier refresh resolves/rejects afterwards and must be ignored
    overlap1.artifacts.reject(new Error('older refresh artifact error'));
    overlap1.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 1,
        total_duration_ms: 100,
        latest_status: 'failed',
        phase_timings: [],
    }));
    overlap1.logs.resolve(jsonResponse([{
        id: 400,
        run_id: 'run-T1-old',
        task_code: 'T1',
        phase: 'design',
        verdict: 'FAIL',
        duration_ms: 100,
        started_at: '2026-12-08T01:00:00Z',
        log_output: 'STALE OVERLAP OUTPUT',
    }]));
    await flushMicrotasks();

    assert.equal(getEl('kpi-runs').textContent, '4');
    assert.equal(getEl('kpi-status').textContent, 'COMPLETED');
    assert.match(getEl('inspector-phase-content').innerHTML, /LATEST REFRESH OUTPUT/);
    assert.equal(sandbox.__inspectorState().artifacts[0].content, '# Latest Refresh');

    // 6. Current-session failure renders cleanly in the active session
    sandbox.refreshInspector();
    const currentFail = takeRequestsFor('T1');
    currentFail.artifacts.resolve(jsonResponse({ error: 'Artifact store unavailable' }, 500));
    currentFail.analytics.resolve(jsonResponse({ error: 'Analytics failed' }, 500));
    currentFail.logs.reject(new Error('Database busy <retry>'));
    await flushMicrotasks();

    assert.equal(getEl('inspector-artifacts').textContent, 'Artifact store unavailable');
    assert.match(getEl('inspector-phase-content').innerHTML, /Failed to load logs: Database busy &lt;retry&gt;/);
    assert.equal(sandbox.__inspectorState().logs.length, 0);

    // 7. Closing inspector while requests are in flight ignores all late arrivals
    sandbox.refreshInspector();
    const closedInflight = takeRequestsFor('T1');
    sandbox.closeLogInspector();
    closedInflight.artifacts.resolve(jsonResponse([{ path: 'late.md', content: '# Late', modified_ms: 1700000003000 }]));
    closedInflight.analytics.resolve(jsonResponse({
        task_code: 'T1',
        total_runs: 7,
        total_duration_ms: 7000,
        latest_status: 'completed',
        phase_timings: [],
    }));
    closedInflight.logs.resolve(jsonResponse([{
        id: 501,
        run_id: 'run-T1-late',
        task_code: 'T1',
        phase: 'verify',
        verdict: 'PASS',
        log_output: 'LATE AFTER CLOSE',
    }]));
    await flushMicrotasks();

    assert.equal(sandbox.__inspectorState().task, null);
    assert.equal(sandbox.__inspectorState().logs.length, 0);
    assert.equal(sandbox.__inspectorState().analytics, null);
    assert.equal(sandbox.__inspectorState().artifacts.length, 0);
    assert.equal(getEl('kpi-runs').textContent, '0');
    assert.equal(getEl('inspector-phase-content').innerHTML, '');
})().catch(err => {
    console.error(err);
    process.exit(1);
});
