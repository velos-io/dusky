'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const html = fs.readFileSync('board.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1];
assert.ok(script, 'served board includes its script');

const elements = new Map();
function element(id) {
    if (!elements.has(id)) {
        elements.set(id, {
            id,
            innerHTML: '',
            textContent: '',
            title: '',
            style: {},
            value: '',
            checked: false,
            disabled: false,
            hidden: false,
            focus() { document.activeElement = this; },
            closest() { return null; },
            setAttribute() {},
            replaceChildren() { this.innerHTML = ''; },
            appendChild() {},
            querySelectorAll() { return []; },
            querySelector() { return null; },
            addEventListener() {},
            classList: {
                _set: new Set(),
                add(c) { this._set.add(c); },
                remove(c) { this._set.delete(c); },
                contains(c) { return this._set.has(c); },
                toggle(c) {
                    if (this._set.has(c)) { this._set.delete(c); return false; }
                    this._set.add(c); return true;
                },
            },
        });
    }
    return elements.get(id);
}

const sseInstances = [];
class FakeEventSource {
    constructor(url) {
        this.url = url;
        this.listeners = new Map();
        sseInstances.push(this);
    }
    addEventListener(type, fn) {
        if (!this.listeners.has(type)) this.listeners.set(type, []);
        this.listeners.get(type).push(fn);
    }
    emit(type, payload) {
        for (const fn of (this.listeners.get(type) || [])) {
            fn({ data: JSON.stringify(payload) });
        }
    }
    close() {}
}

const document = {
    activeElement: null,
    getElementById: element,
    querySelectorAll() { return []; },
    querySelector() { return null; },
    createElement(tag) {
        return {
            tagName: tag,
            className: '',
            innerHTML: '',
            textContent: '',
            style: {},
            dataset: {},
            setAttribute() {},
            appendChild() {},
            addEventListener() {},
            classList: { add() {}, remove() {}, contains() { return false; } },
        };
    },
    addEventListener() {},
    documentElement: { removeAttribute() {}, setAttribute() {} },
};

let statusLogText = [
    'task:',
    '  status: complete',
    'requirement:',
    '  status: complete',
    '  started: "2026-12-16T10:00:00Z"',
    '  completed: "2026-12-16T10:00:12Z"',
    'design:',
    '  status: pending',
    'implement:',
    '  status: pending',
    'verify:',
    '  status: pending',
    'review:',
    '  status: pending',
    'git-commit:',
    '  status: pending',
].join('\n');

let initialLogs = [
    {
        id: 1,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'requirement',
        status: 'completed',
        verdict: 'PASS',
        log_output: 'Requirement complete',
        started_at: '2026-12-16T10:00:00Z',
        completed_at: '2026-12-16T10:00:12Z',
        duration_ms: 12000,
    },
];

const context = vm.createContext({
    window: {},
    document,
    Headers,
    EventSource: FakeEventSource,
    setInterval() {},
    setTimeout(callback) { callback(); },
    async fetch(path) {
        if (path === '/api/health') return { ok: true, json: async () => ({ service: 'fixture', status: 'ok' }) };
        if (path === '/api/settings') return { ok: true, json: async () => ({ slots: [], parallelism: 1, provider: 'claude', available_providers: [] }) };
        if (path === '/api/bin') return { ok: true, json: async () => [] };
        if (path === '/api/tasks') {
            return {
                ok: true,
                json: async () => [{
                    code: 'T1',
                    slug: 'live-steps-task',
                    title: 'Live steps task',
                    priority: 'HIGH',
                    stage: 'IN_PROGRESS',
                    status: 'DESIGN_IN_PROGRESS',
                    created: '2026-12-16T09:59:00Z',
                    started_at: '2026-12-16T10:00:00Z',
                    last_updated: '2026-12-16T10:00:12Z',
                    paused: false,
                    pid: 5555,
                    queued: false,
                }],
            };
        }
        if (path.endsWith('/artifacts')) {
            return { ok: true, json: async () => [{ path: 'status.log', content: statusLogText, modified_ms: 1 }] };
        }
        if (path.endsWith('/logs')) {
            return { ok: true, json: async () => initialLogs };
        }
        if (path.endsWith('/analytics')) {
            return { ok: true, json: async () => ({ total_runs: 1, total_duration_ms: 12000, phase_timings: initialLogs, latest_status: 'running' }) };
        }
        throw new Error(`unexpected fetch: ${path}`);
    },
});

const run = source => vm.runInContext(source, context, { timeout: 1000 });
const settle = () => new Promise(resolve => setImmediate(resolve));

function rowHtml(stage) {
    const tableHtml = element('inspector-steps-table-container').innerHTML;
    const match = tableHtml.match(new RegExp(`<tr data-stage="${stage}">([\\s\\S]*?)</tr>`));
    assert.ok(match, `row found for stage ${stage}`);
    return match[1];
}

async function verify() {
    run(script);
    await settle();
    await settle();

    // Open inspector for T1: requirement is complete (12.0s), design..git-commit are pending.
    run("openLogInspector('T1')");
    await settle();
    await settle();

    const tableHtml1 = element('inspector-steps-table-container').innerHTML;
    assert.ok(tableHtml1.includes('<th>Duration</th>'), 'Duration column header rendered');

    const hasPass = (html) => html.includes('data-inspector-action="verdict"') && html.includes('data-verdict="pass"');
    const hasFail = (html) => html.includes('data-inspector-action="verdict"') && html.includes('data-verdict="fail"');
    const hasRerun = (html) => html.includes('data-inspector-action="rerun"');
    const hasAnyAction = (html) => html.includes('data-inspector-action="verdict"') || hasRerun(html);

    // 1. Duration formatting & action rules on initial open:
    //    - task: no action buttons, and never inline onclick JS interpolation
    assert.ok(!tableHtml1.includes('onclick="overrideVerdict') && !tableHtml1.includes('onclick="rerunStage'));
    assert.ok(!hasAnyAction(rowHtml('task')));
    //    - requirement (latest completed tail stage): shows 12.0s, NO Pass button, DOES allow Fail & Rerun
    const reqRow1 = rowHtml('requirement');
    assert.ok(reqRow1.includes('✓ complete'));
    assert.ok(reqRow1.includes('12.0s'));
    assert.ok(!hasPass(reqRow1), 'completed tail stage must not show Pass button');
    assert.ok(hasFail(reqRow1));
    assert.ok(hasRerun(reqRow1));
    //    - pending steps (design, implement, verify, review, git-commit): '-' duration and ZERO action buttons
    for (const pendingStage of ['design', 'implement', 'verify', 'review', 'git-commit']) {
        const r = rowHtml(pendingStage);
        assert.ok(r.includes('○ pending'), `${pendingStage} starts pending`);
        assert.ok(r.includes('<td class="step-duration-cell"'), `${pendingStage} has duration cell`);
        assert.ok(!hasAnyAction(r), `pending ${pendingStage} must not render tick/cross/rollback`);
    }

    // 2. Live SSE transition while modal stays open (WITHOUT refetching status.log!):
    //    design starts running -> design transitions from pending to running, and requirement (now earlier succeeded) loses all action buttons!
    const sse = sseInstances.at(-1);
    assert.ok(sse, 'SSE stream connected');
    sse.emit('phase_log', {
        id: 2,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'design',
        status: 'running',
        verdict: null,
        log_output: 'Designing...',
        started_at: '2026-12-16T10:00:15Z',
        completed_at: null,
        duration_ms: null,
    });

    assert.ok(rowHtml('design').includes('⚡ running'), 'design pill updates live from pending to running');
    assert.ok(
        !hasAnyAction(rowHtml('requirement')),
        'earlier succeeded requirement stage must hide fail/rollback/retry once design advances'
    );
    // Phase header for requirement (index 0) must also hide Pass/Fail/Rerun now that it is an earlier succeeded stage.
    run('selectInspectorPhase(0)');
    const reqHeaderHtml = element('inspector-phase-content').innerHTML;
    assert.ok(!hasAnyAction(reqHeaderHtml));

    // 3. Live SSE completion of design (75s -> 1m 15s) while modal stays open:
    sse.emit('phase_log', {
        id: 2,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'design',
        status: 'completed',
        verdict: 'PASS',
        log_output: 'Design complete',
        started_at: '2026-12-16T10:00:15Z',
        completed_at: '2026-12-16T10:01:30Z',
        duration_ms: 75000,
    });
    const designDone = rowHtml('design');
    assert.ok(designDone.includes('✓ complete'), 'design pill transitions live to complete without closing modal');
    assert.ok(designDone.includes('1m 15s'), 'duration formats 75000ms as 1m 15s');
    assert.ok(designDone.includes('2026-12-16 10:01:30Z'), 'finished timestamp updates live');
    assert.ok(!hasPass(designDone), 'succeeded latest tail stage omits Pass');
    assert.ok(hasRerun(designDone), 'succeeded latest tail stage allows Rerun');

    // 4. Live SSE failure on verify (850ms) -> verify shows Pass, Fail, Rerun; design now hides all actions!
    sse.emit('phase_log', {
        id: 3,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'verify',
        status: 'failed',
        verdict: 'FAIL',
        log_output: 'Verify failed',
        started_at: '2026-12-16T10:02:00Z',
        completed_at: '2026-12-16T10:02:00.850Z',
        duration_ms: 850,
    });
    const verifyFail = rowHtml('verify');
    assert.ok(verifyFail.includes('✕ failed'));
    assert.ok(verifyFail.includes('850ms'));
    assert.ok(hasPass(verifyFail) && hasFail(verifyFail) && hasRerun(verifyFail));
    assert.ok(!hasAnyAction(rowHtml('design')));
    assert.ok(!hasAnyAction(rowHtml('review')));

    // 5. Completed git-commit hides actions even on the final step.
    sse.emit('phase_log', {
        id: 4,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'git-commit',
        status: 'completed',
        verdict: 'PASS',
        log_output: 'Committed',
        started_at: '2026-12-16T10:03:00Z',
        completed_at: '2026-12-16T10:03:02Z',
        duration_ms: 2000,
    });
    const commitDone = rowHtml('git-commit');
    assert.ok(commitDone.includes('✓ complete'));
    assert.ok(commitDone.includes('2.0s'));
    assert.ok(!hasAnyAction(commitDone));
}

verify().catch(err => {
    console.error(err);
    process.exit(1);
});
