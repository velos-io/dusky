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
        slug: 'modal-dismiss-target',
        title: 'Modal dismiss target',
        priority: 'HIGH',
        stage: 'PENDING',
        status: 'BACKLOG',
        created: '2026-12-16T09:00:00Z',
        last_updated: '2026-12-16T09:10:00Z',
        paused: false,
        pid: null,
        queued: false,
    },
];

const settingsPayload = {
    theme: 'dark',
    parallelism: 2,
    provider: 'gemini',
    available_providers: [],
    active_slots: 0,
    slots: [],
};

function startServer() {
    const server = http.createServer((req, res) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        if (url.pathname === '/' || url.pathname === '/index.html') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(html);
            return;
        }
        if (url.pathname === '/assets/marked.js' || url.pathname === '/assets/purify.js' || url.pathname === '/assets/mermaid.js') {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end('');
            return;
        }
        if (url.pathname === '/api/health') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ service: 'fixture', status: 'ok' }));
            return;
        }
        if (url.pathname === '/api/tasks') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(tasks));
            return;
        }
        if (url.pathname === '/api/settings') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(settingsPayload));
            return;
        }
        if (url.pathname === '/api/bin') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/logs') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/analytics') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ total_runs: 0, total_duration_ms: 0, phases: [] }));
            return;
        }
        if (url.pathname === '/api/tasks/T1/artifacts') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/commentary') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/questions') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/overrides') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/tasks/T1/stream') {
            res.writeHead(200, {
                'Content-Type': 'text/event-stream',
                'Cache-Control': 'no-cache',
                Connection: 'keep-alive',
            });
            res.write('event: connected\ndata: {}\n\n');
            return;
        }
        res.writeHead(404, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: 'not found' }));
    });
    return new Promise(resolve => {
        server.listen(0, '127.0.0.1', () => {
            const addr = server.address();
            resolve({ server, origin: `http://127.0.0.1:${addr.port}` });
        });
    });
}

async function isModalOpen(page, id) {
    return page.locator(`#${id}`).evaluate(el => el.classList.contains('open'));
}

async function run() {
    const { server, origin } = await startServer();
    const browser = await chromium.launch({ headless: true });
    try {
        const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
        await page.addInitScript(() => {
            window.__sseStats = { opened: 0, closed: 0 };
            class MockEventSource {
                constructor(url) {
                    this.url = url;
                    this.closed = false;
                    this.listeners = {};
                    window.__sseStats.opened += 1;
                }
                addEventListener(type, fn) {
                    this.listeners[type] = this.listeners[type] || [];
                    this.listeners[type].push(fn);
                }
                close() {
                    if (!this.closed) {
                        this.closed = true;
                        window.__sseStats.closed += 1;
                    }
                }
            }
            window.EventSource = MockEventSource;
        });

        await page.goto(origin);
        await page.locator('#task-card-T1').waitFor({ state: 'visible' });

        // 1. New Task modal: inside click and drag-out preserve modal; backdrop click closes it.
        await page.locator('button', { hasText: '+ New Task' }).click();
        assert.equal(await isModalOpen(page, 'new-task-modal'), true);
        await page.locator('#new-task-modal .modal-card h2').click();
        assert.equal(await isModalOpen(page, 'new-task-modal'), true, 'inside click must not close modal');

        // Drag from inside modal card to backdrop edge should not dismiss.
        const cardBox = await page.locator('#new-task-modal .modal-card').boundingBox();
        await page.mouse.move(cardBox.x + 20, cardBox.y + 20);
        await page.mouse.down();
        await page.mouse.move(8, 8);
        await page.mouse.up();
        assert.equal(await isModalOpen(page, 'new-task-modal'), true, 'drag from card to backdrop must not close modal');

        // Direct backdrop click closes modal.
        await page.mouse.click(8, 8);
        assert.equal(await isModalOpen(page, 'new-task-modal'), false, 'backdrop click must close new-task-modal');

        // 2. Settings modal closes on Escape.
        await page.locator('button[title="Settings & Concurrency"]').click();
        assert.equal(await isModalOpen(page, 'settings-modal'), true);
        await page.keyboard.press('Escape');
        assert.equal(await isModalOpen(page, 'settings-modal'), false, 'Escape must close settings-modal');

        // 3. Non-fullscreen inspector closes on backdrop click and cleans up SSE.
        await page.locator('#task-card-T1 [data-card-control="inspect"]').click();
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true);
        const sseBeforeClose = await page.evaluate(() => ({ ...window.__sseStats }));
        assert.equal(sseBeforeClose.opened, 1);
        assert.equal(sseBeforeClose.closed, 0);

        await page.mouse.click(5, 5);
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), false, 'backdrop click must close non-fullscreen inspector');
        const sseAfterBackdrop = await page.evaluate(() => ({ ...window.__sseStats }));
        assert.equal(sseAfterBackdrop.closed, 1, 'backdrop close must disconnect SSE via closeLogInspector');

        // 4. Full-screen inspector is protected from Escape and backdrop clicks,
        //    but nested modals on top (delete-task-modal) still dismiss cleanly.
        await page.locator('#task-card-T1 [data-card-control="inspect"]').click();
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true);
        await page.locator('#inspector-fullscreen-btn').click();
        assert.equal(
            await page.locator('#log-inspector-card').evaluate(el => el.classList.contains('fullscreen')),
            true
        );

        await page.keyboard.press('Escape');
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true, 'Escape must not close fullscreen inspector');

        await page.mouse.click(2, 2);
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true, 'backdrop click must not close fullscreen inspector');

        // Open nested delete confirmation modal above fullscreen inspector.
        await page.locator('#inspector-delete-btn').click();
        assert.equal(await isModalOpen(page, 'delete-task-modal'), true);

        // Escape dismisses only the nested modal.
        await page.keyboard.press('Escape');
        assert.equal(await isModalOpen(page, 'delete-task-modal'), false, 'Escape must close nested delete-task-modal');
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true, 'fullscreen inspector must remain open after nested close');

        // Second Escape still protects fullscreen inspector.
        await page.keyboard.press('Escape');
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true, 'second Escape must still not close fullscreen inspector');

        // Backdrop click on nested modal closes only the nested modal.
        await page.locator('#inspector-delete-btn').click();
        assert.equal(await isModalOpen(page, 'delete-task-modal'), true);
        await page.mouse.click(8, 8);
        assert.equal(await isModalOpen(page, 'delete-task-modal'), false, 'backdrop click must close nested delete-task-modal');
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), true, 'fullscreen inspector must remain open after nested backdrop click');

        // 5. Restoring from full screen allows Escape to close inspector and disconnect SSE.
        await page.locator('#inspector-fullscreen-btn').click();
        assert.equal(
            await page.locator('#log-inspector-card').evaluate(el => el.classList.contains('fullscreen')),
            false
        );
        await page.keyboard.press('Escape');
        assert.equal(await isModalOpen(page, 'log-inspector-modal'), false, 'Escape must close restored inspector');
        const sseFinal = await page.evaluate(() => ({ ...window.__sseStats }));
        assert.equal(sseFinal.closed, 2, 'Escape close must disconnect SSE via closeLogInspector');
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
