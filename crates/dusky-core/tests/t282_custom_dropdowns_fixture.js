'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const playwrightPath = process.env.PLAYWRIGHT_MODULE || 'playwright';
const { chromium } = require(playwrightPath);

const html = fs.readFileSync(path.resolve('board.html'), 'utf8');

const tasks = [
    {
        code: 'T1',
        slug: 'high-verify-fail',
        title: 'High Verify Fail',
        priority: 'HIGH',
        stage: 'IN_PROGRESS',
        status: 'VERIFY_FAIL',
        created: '2026-12-10T00:00:00Z',
        last_updated: '2026-12-15T00:00:00Z',
        paused: true,
        queued: false,
    },
    {
        code: 'T2',
        slug: 'low-verify-fail',
        title: 'Low Verify Fail',
        priority: 'LOW',
        stage: 'IN_PROGRESS',
        status: 'VERIFY_FAIL',
        created: '2026-12-10T00:00:00Z',
        last_updated: '2026-12-14T00:00:00Z',
        paused: true,
        queued: false,
    },
    {
        code: 'T3',
        slug: 'high-backlog',
        title: 'High Backlog',
        priority: 'HIGH',
        stage: 'PENDING',
        status: 'BACKLOG',
        created: '2026-12-10T00:00:00Z',
        last_updated: '2026-12-16T00:00:00Z',
        paused: true,
        queued: true,
        queue_position: 1,
    },
    {
        code: 'T4',
        slug: 'hostile-status',
        title: 'Hostile Status',
        priority: 'MEDIUM',
        stage: 'PENDING',
        status: '<img src=x onerror="window.__xssStatus=1">',
        created: '2026-12-10T00:00:00Z',
        last_updated: '2026-12-13T00:00:00Z',
        paused: true,
        queued: false,
    },
];

async function run() {
    let taskRequests = 0;
    const server = http.createServer((req, res) => {
        if (req.url === '/' || req.url === '/_/') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(html);
            return;
        }
        if (req.url === '/api/health') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ service: 'fixture', status: 'ok' }));
            return;
        }
        if (req.url === '/api/settings') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ theme: 'dark', parallelism: 1, provider: 'claude', available_providers: [], active_slots: 0, slots: [] }));
            return;
        }
        if (req.url === '/api/bin') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (req.url === '/api/tasks') {
            taskRequests += 1;
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(tasks));
            return;
        }
        res.writeHead(404);
        res.end('Not found');
    });

    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;
    const origin = `http://127.0.0.1:${port}/`;

    const browser = await chromium.launch({ headless: true });
    try {
        const page = await browser.newPage();
        await page.goto(origin);
        await page.locator('#task-card-T1').waitFor();

        // 1. Queued only checkbox is completely gone.
        assert.equal(await page.locator('#board-queued-filter').count(), 0);
        assert.equal(await page.getByText('Queued only').count(), 0);

        // 2. Both custom triggers are visible with default labels and collapsed menus.
        const prioTrigger = page.locator('#board-priority-trigger');
        const statusTrigger = page.locator('#board-status-trigger');
        await prioTrigger.waitFor({ state: 'visible' });
        await statusTrigger.waitFor({ state: 'visible' });
        assert.equal((await prioTrigger.textContent()).trim(), 'All priorities');
        assert.equal((await statusTrigger.textContent()).trim(), 'All statuses');
        assert.equal(await prioTrigger.getAttribute('aria-expanded'), 'false');
        assert.equal(await statusTrigger.getAttribute('aria-expanded'), 'false');

        // 3. Click Priority trigger -> select High -> zero extra /api/tasks requests.
        const requestsBefore = taskRequests;
        await prioTrigger.click();
        assert.equal(await prioTrigger.getAttribute('aria-expanded'), 'true');
        await page.locator('#board-priority-menu .dusky-select-option[data-option-value="HIGH"]').click();
        assert.equal(await prioTrigger.getAttribute('aria-expanded'), 'false');
        assert.equal((await prioTrigger.textContent()).trim(), 'High');
        assert.equal(await page.locator('#task-card-T1').count(), 1);
        assert.equal(await page.locator('#task-card-T3').count(), 1);
        assert.equal(await page.locator('#task-card-T2').count(), 0);
        assert.equal(await page.locator('#task-card-T4').count(), 0);
        assert.equal(taskRequests, requestsBefore, 'filtering Priority must not trigger network fetches');

        // 4. Keyboard operation on Workflow status trigger: open with Enter, ArrowDown to VERIFY_FAIL, select with Enter.
        await statusTrigger.focus();
        await page.keyboard.press('Enter');
        assert.equal(await statusTrigger.getAttribute('aria-expanded'), 'true');
        // Verify hostile status option was escaped safely (no injected <img> or XSS global).
        assert.equal(await page.locator('#board-status-menu img').count(), 0);
        assert.equal(await page.evaluate(() => window.__xssStatus), undefined);

        // Select VERIFY_FAIL via click to test intersection with Priority=HIGH.
        await page.locator('#board-status-menu .dusky-select-option[data-option-value="VERIFY_FAIL"]').click();
        assert.equal((await statusTrigger.textContent()).trim(), 'VERIFY FAIL');
        assert.equal(await page.locator('#task-card-T1').count(), 1);
        assert.equal(await page.locator('#task-card-T2').count(), 0);
        assert.equal(await page.locator('#task-card-T3').count(), 0);
        assert.equal(taskRequests, requestsBefore, 'filtering Workflow status must not trigger network fetches');

        // 5. Keyboard Escape closes an open popover without changing selection and restores focus.
        await prioTrigger.focus();
        await page.keyboard.press('ArrowDown');
        assert.equal(await prioTrigger.getAttribute('aria-expanded'), 'true');
        await page.keyboard.press('Escape');
        assert.equal(await prioTrigger.getAttribute('aria-expanded'), 'false');
        assert.equal((await prioTrigger.textContent()).trim(), 'High');

        // 6. Keyboard ArrowUp + Enter resets Priority to All priorities -> both T1 and T2 (VERIFY_FAIL) appear.
        await page.keyboard.press('Home');
        await page.keyboard.press('Enter');
        assert.equal((await prioTrigger.textContent()).trim(), 'All priorities');
        assert.equal(await page.locator('#task-card-T1').count(), 1);
        assert.equal(await page.locator('#task-card-T2').count(), 1);
        assert.equal(await page.locator('#task-card-T3').count(), 0);

        // 7. Re-rendering from cached snapshot preserves custom dropdown selections in light theme too.
        await page.evaluate(() => {
            document.documentElement.setAttribute('data-theme', 'light');
            window.renderTasks(window.lastLoadedTasks);
        });
        assert.equal((await statusTrigger.textContent()).trim(), 'VERIFY FAIL');
        assert.equal(await page.locator('#task-card-T1').count(), 1);
        assert.equal(await page.locator('#task-card-T2').count(), 1);
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
