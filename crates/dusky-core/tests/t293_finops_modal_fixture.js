'use strict';

const assert = require('assert');
const fs = require('fs');
const http = require('http');
const { chromium } = require('playwright');

const htmlPath = process.argv[2];
if (!htmlPath) {
    console.error('Usage: node t293_finops_modal_fixture.js <dashboard.html>');
    process.exit(2);
}
const dashboardHtml = fs.readFileSync(htmlPath, 'utf8');

const overviewPayload = {
    scope: 'project',
    project_root: '/Users/demo/agent-orc',
    project_name: 'agent-orc',
    total_input_tokens: 4000,
    total_output_tokens: 1300,
    total_cache_read_tokens: 20000,
    total_cache_write_tokens: 500,
    total_tokens: 25800,
    total_cost_usd: 0.06,
    tracked_tasks: 1,
    tasks: [
        {
            task_code: 'T293',
            runs: 1,
            stages_recorded: 2,
            models: ['claude-sonnet-4-5'],
            input_tokens: 4000,
            output_tokens: 1300,
            cache_read_tokens: 20000,
            cache_write_tokens: 500,
            total_tokens: 25800,
            cost_usd: 0.06,
            has_cost: true,
            last_activity: '2026-12-17T00:00:20Z',
        },
    ],
};

const globalOverviewPayload = {
    scope: 'global',
    store_path: '/Users/demo/.dusky/finops.db',
    current_project_root: '/Users/demo/agent-orc',
    total_input_tokens: 10000,
    total_output_tokens: 2500,
    total_cache_read_tokens: 22000,
    total_cache_write_tokens: 500,
    total_tokens: 35000,
    total_cost_usd: 0.14,
    has_cost: true,
    tracked_projects: 2,
    tracked_tasks: 2,
    projects: [
        {
            project_root: '/Users/demo/other-service',
            project_name: 'other-service',
            is_current_project: false,
            tracked_tasks: 1,
            runs: 1,
            stages_recorded: 1,
            models: ['gpt-5.4'],
            input_tokens: 6000,
            output_tokens: 1200,
            cache_read_tokens: 2000,
            cache_write_tokens: 0,
            total_tokens: 9200,
            cost_usd: 0.08,
            has_cost: true,
            last_activity: '2026-12-17T01:00:00Z',
        },
        {
            project_root: '/Users/demo/agent-orc',
            project_name: 'agent-orc',
            is_current_project: true,
            tracked_tasks: 1,
            runs: 1,
            stages_recorded: 2,
            models: ['claude-sonnet-4-5'],
            input_tokens: 4000,
            output_tokens: 1300,
            cache_read_tokens: 20000,
            cache_write_tokens: 500,
            total_tokens: 25800,
            cost_usd: 0.06,
            has_cost: true,
            last_activity: '2026-12-17T00:00:20Z',
        },
    ],
};

const otherProjectOverviewPayload = {
    scope: 'global',
    project_root: '/Users/demo/other-service',
    project_name: 'other-service',
    total_input_tokens: 6000,
    total_output_tokens: 1200,
    total_cache_read_tokens: 2000,
    total_cache_write_tokens: 0,
    total_tokens: 9200,
    total_cost_usd: 0.08,
    tracked_tasks: 1,
    tasks: [
        {
            task_code: 'T77',
            runs: 1,
            stages_recorded: 1,
            models: ['gpt-5.4'],
            input_tokens: 6000,
            output_tokens: 1200,
            cache_read_tokens: 2000,
            cache_write_tokens: 0,
            total_tokens: 9200,
            cost_usd: 0.08,
            has_cost: true,
            last_activity: '2026-12-17T01:00:00Z',
        },
    ],
};

const otherTaskDetailPayload = {
    summary: otherProjectOverviewPayload.tasks[0],
    phases: [
        {
            run_id: 'run-other-1',
            phase: 'implement',
            status: 'complete',
            model: 'gpt-5.4',
            input_tokens: 6000,
            output_tokens: 1200,
            cache_read_tokens: 2000,
            cache_write_tokens: 0,
            total_tokens: 9200,
            cost_usd: 0.08,
            duration_ms: 9500,
            started_at: '2026-12-17T01:00:00Z',
        },
    ],
};

const taskDetailPayload = {
    summary: overviewPayload.tasks[0],
    phases: [
        {
            id: 1,
            run_id: 'run-t293-1',
            phase: 'requirement',
            status: 'complete',
            model: 'claude-sonnet-4-5',
            input_tokens: 1500,
            output_tokens: 400,
            cache_read_tokens: 6000,
            cache_write_tokens: 500,
            total_tokens: 8400,
            cost_usd: 0.025,
            duration_ms: 4000,
            started_at: '2026-12-17T00:00:01Z',
        },
        {
            id: 2,
            run_id: 'run-t293-1',
            phase: 'implement',
            status: 'complete',
            model: 'claude-sonnet-4-5',
            input_tokens: 2500,
            output_tokens: 900,
            cache_read_tokens: 14000,
            cache_write_tokens: 0,
            total_tokens: 17400,
            cost_usd: 0.035,
            duration_ms: 14000,
            started_at: '2026-12-17T00:00:06Z',
        },
    ],
};

const tasksPayload = [
    {
        code: 'T293',
        slug: 'finops-telemetry',
        title: 'FinOps Token & Cost Accounting',
        status: 'IMPLEMENT_DONE',
        stage: 'IN_PROGRESS',
        priority: 'HIGH',
        created: '2026-12-17T00:00:00Z',
        last_updated: '2026-12-17T00:00:20Z',
        paused: false,
        archived: false,
    },
];

async function run() {
    const server = http.createServer((req, res) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        if (url.pathname === '/') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(dashboardHtml);
            return;
        }
        if (url.pathname === '/docs') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end('<!doctype html><html><body><h1>Dusky User Guide</h1></body></html>');
            return;
        }
        if (url.pathname.startsWith('/assets/')) {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end('');
            return;
        }
        res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
        if (url.pathname === '/api/health') {
            res.end(JSON.stringify({ service: 'dusky', status: 'ok' }));
        } else if (url.pathname === '/api/settings') {
            res.end(JSON.stringify({
                theme: 'light',
                parallelism: 1,
                provider: 'claude',
                available_providers: [{ id: 'claude', name: 'Claude', binary: 'claude', accessible: true }],
                active_slots: 0,
                slots: [],
                provider_settings: {},
                provider_args: {},
                archive_days: 3,
                auto_archive: true,
                session_mode: 'build',
            }));
        } else if (url.pathname === '/api/bin') {
            res.end('[]');
        } else if (url.pathname === '/api/tasks') {
            res.end(JSON.stringify(tasksPayload));
        } else if (url.pathname === '/api/finops') {
            const scope = url.searchParams.get('scope');
            const project = url.searchParams.get('project');
            if (scope === 'global' && project === '/Users/demo/other-service') {
                res.end(JSON.stringify(otherProjectOverviewPayload));
            } else if (scope === 'global') {
                res.end(JSON.stringify(globalOverviewPayload));
            } else {
                res.end(JSON.stringify(overviewPayload));
            }
        } else if (url.pathname === '/api/tasks/T293/finops') {
            res.end(JSON.stringify(taskDetailPayload));
        } else if (url.pathname === '/api/tasks/T77/finops') {
            res.end(JSON.stringify(otherTaskDetailPayload));
        } else {
            res.end('[]');
        }
    });

    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;
    const browser = await chromium.launch({ headless: true });

    try {
        const page = await browser.newPage({ viewport: { width: 1280, height: 840 } });
        await page.goto(`http://127.0.0.1:${port}/`, { waitUntil: 'domcontentloaded' });

        // 1. Header FinOps icon button renders with spend badge
        await page.locator('#finops-btn').waitFor({ state: 'visible' });
        await page.waitForFunction(() => {
            const b = document.getElementById('finops-header-badge');
            return b && b.textContent.includes('$0.060');
        });

        // 2. Click header FinOps icon -> opens overlay modal with workspace overview
        await page.locator('#finops-btn').click();
        await page.locator('#finops-modal.open').waitFor({ state: 'visible' });
        await page.locator('[data-finops-task="T293"]').waitFor({ state: 'visible' });
        assert.equal(await page.locator('#finops-kpi-input').textContent(), '4.0k');
        assert.equal(await page.locator('#finops-kpi-output').textContent(), '1.3k');
        assert.equal(await page.locator('#finops-kpi-cost').textContent(), '$0.060');
        assert.ok((await page.locator('#finops-kpi-cache').textContent()).includes('83% hit'));

        // 3. Click T293 row in overview -> drills down into per-stage FinOps breakdown
        await page.locator('[data-finops-task="T293"]').click();
        await page.locator('#finops-back-btn').waitFor({ state: 'visible' });
        await page.locator('#finops-table-container table').waitFor({ state: 'visible' });
        const tableText = await page.locator('#finops-table-container').textContent();
        assert.ok(tableText.includes('requirement') && tableText.includes('implement'));
        assert.ok(tableText.includes('$0.025') && tableText.includes('$0.035'));

        // 4. Switch to Global (All Projects) scope -> shows cross-project KPIs and project list
        await page.locator('#finops-scope-global').click();
        await page.locator('[data-finops-project="/Users/demo/other-service"]').waitFor({ state: 'visible' });
        assert.equal(await page.locator('#finops-kpi-input').textContent(), '10.0k');
        assert.equal(await page.locator('#finops-kpi-cost').textContent(), '$0.140');
        const globalTableText = await page.locator('#finops-table-container').textContent();
        assert.ok(globalTableText.includes('other-service') && globalTableText.includes('agent-orc'));
        assert.ok(globalTableText.includes('Current'));

        // 5. Drill into another repository (other-service -> T77 -> per-stage breakdown)
        await page.locator('[data-finops-project="/Users/demo/other-service"]').click();
        await page.locator('[data-finops-task="T77"]').waitFor({ state: 'visible' });
        assert.equal(await page.locator('#finops-kpi-cost').textContent(), '$0.080');
        await page.locator('[data-finops-task="T77"]').click();
        await page.locator('#finops-table-container table').waitFor({ state: 'visible' });
        const otherStageText = await page.locator('#finops-table-container').textContent();
        assert.ok(otherStageText.includes('gpt-5.4') && otherStageText.includes('$0.080'));

        // 6. Navigate back to project task list and then back to All Projects
        await page.locator('#finops-back-btn').click();
        await page.locator('[data-finops-task="T77"]').waitFor({ state: 'visible' });
        await page.locator('#finops-back-btn').click();
        await page.locator('[data-finops-project="/Users/demo/other-service"]').waitFor({ state: 'visible' });

        // 7. Press Escape -> closes FinOps overlay modal
        await page.keyboard.press('Escape');
        await page.waitForFunction(() => !document.getElementById('finops-modal').classList.contains('open'));

        // 8. Click FinOps icon directly on the T293 task card -> opens modal directly on T293 per-stage view
        await page.locator('[data-card-action="finops"][data-task-code="T293"]').click();
        await page.locator('#finops-modal.open').waitFor({ state: 'visible' });
        await page.locator('#finops-table-container table').waitFor({ state: 'visible' });
        const title = await page.locator('#finops-modal-title').textContent();
        assert.ok(title.includes('T293'), `expected T293 title, got ${title}`);

        // 9. Click backdrop outside modal card -> closes FinOps overlay modal
        await page.mouse.click(10, 10);
        await page.waitForFunction(() => !document.getElementById('finops-modal').classList.contains('open'));

        // 10. Help/Docs modal opens via header button, loads /docs in iframe, and closes via Escape
        await page.locator('#docs-btn').click();
        await page.locator('#docs-modal.open').waitFor({ state: 'visible' });
        const frameSrc = await page.locator('#docs-modal-frame').getAttribute('src');
        assert.equal(frameSrc, '/docs');
        await page.keyboard.press('Escape');
        await page.waitForFunction(() => !document.getElementById('docs-modal').classList.contains('open'));

        // 11. Settings modal Flow Session Mode uses custom CSS dropdown (not native select)
        await page.locator('button[onclick="openSettingsModal()"]').click();
        await page.locator('#settings-modal.open').waitFor({ state: 'visible' });
        await page.locator('#setting-session-mode-trigger').click();
        await page.locator('#setting-session-mode-menu .dusky-select-option[data-option-value="plan-build"]').click();
        assert.equal(await page.locator('#setting-session-mode').inputValue(), 'plan-build');
        assert.ok((await page.locator('#setting-session-mode-label').textContent()).includes('Plan + Build'));
        await page.keyboard.press('Escape');
        await page.waitForFunction(() => !document.getElementById('settings-modal').classList.contains('open'));
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
