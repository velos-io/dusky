'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const playwrightPath = process.env.PLAYWRIGHT_MODULE || 'playwright';
const { chromium } = require(playwrightPath);

const html = fs.readFileSync(path.resolve('board.html'), 'utf8');
const markedJs = fs.readFileSync(path.resolve('marked.js'), 'utf8');
const purifyJs = fs.readFileSync(path.resolve('purify.js'), 'utf8');

const reqMarkdown = [
    '# Requirement Specification',
    '',
    '- Supports **sanitised Markdown** preview',
    '- Preserves `raw source` toggle',
    '',
    '<script>window.__xssPhase = 1;</script>',
    '',
    '<img src="https://evil.example/x.png" alt="Untrusted" onerror="window.__xssPhase = 2">',
    '',
    '[Danger](javascript:window.__xssPhase=3)',
].join('\n');

const designMarkdown = [
    '## Technical Design',
    '',
    '| Component | Role |',
    '| --- | --- |',
    '| `selectInspectorPhase` | Renders preview & source |',
].join('\n');

const runningOutput = 'Streaming compiler output...\n# Not yet completed\n';

const tasks = [
    {
        code: 'T1',
        slug: 'markdown-phase-tabs',
        title: 'Markdown phase tabs',
        priority: 'HIGH',
        stage: 'IN_PROGRESS',
        status: 'IMPLEMENT_IN_PROGRESS',
        created: '2026-12-16T09:00:00Z',
        started_at: '2026-12-16T09:05:00Z',
        last_updated: '2026-12-16T09:10:00Z',
        paused: false,
        pid: 4242,
        queued: false,
    },
];

const logs = [
    {
        id: 1,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'requirement',
        status: 'completed',
        verdict: 'PASS',
        log_output: reqMarkdown,
        started_at: '2026-12-16T09:05:00Z',
        completed_at: '2026-12-16T09:06:00Z',
        duration_ms: 60000,
    },
    {
        id: 2,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'design',
        status: 'completed',
        verdict: 'PASS',
        log_output: designMarkdown,
        started_at: '2026-12-16T09:06:00Z',
        completed_at: '2026-12-16T09:07:30Z',
        duration_ms: 90000,
    },
    {
        id: 3,
        run_id: 'run-T1-1',
        task_code: 'T1',
        phase: 'implement',
        status: 'running',
        verdict: null,
        log_output: runningOutput,
        started_at: '2026-12-16T09:07:30Z',
        completed_at: null,
        duration_ms: null,
    },
];

async function run() {
    const server = http.createServer((req, res) => {
        if (req.url === '/' || req.url === '/_/') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(html);
            return;
        }
        if (req.url === '/assets/marked.js') {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end(markedJs);
            return;
        }
        if (req.url === '/assets/purify.js') {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end(purifyJs);
            return;
        }
        if (req.url === '/assets/mermaid.js') {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end('');
            return;
        }
        if (req.url === '/api/health') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ service: 'fixture', status: 'ok' }));
            return;
        }
        if (req.url === '/api/settings') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ theme: 'dark', parallelism: 1, provider: 'claude', available_providers: [], active_slots: 1, slots: [] }));
            return;
        }
        if (req.url === '/api/bin') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (req.url === '/api/tasks') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(tasks));
            return;
        }
        if (req.url === '/api/tasks/T1/artifacts') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([{
                path: 'status.log',
                content: 'task:\n  status: complete\nrequirement:\n  status: complete\ndesign:\n  status: complete\nimplement:\n  status: in_progress\n',
                modified_ms: 1,
            }]));
            return;
        }
        if (req.url === '/api/tasks/T1/analytics') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ total_runs: 1, total_duration_ms: 150000, phase_timings: logs, latest_status: 'running' }));
            return;
        }
        if (req.url === '/api/tasks/T1/logs') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(logs));
            return;
        }
        if (req.url === '/api/tasks/T1/stream') {
            res.writeHead(200, { 'Content-Type': 'text/event-stream', 'Cache-Control': 'no-cache' });
            res.write('event: connected\ndata: {"task_code":"T1","status":"connected"}\n\n');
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
        await page.addInitScript(() => {
            window.__copiedTexts = [];
            Object.defineProperty(navigator, 'clipboard', {
                value: {
                    writeText(text) {
                        window.__copiedTexts.push(text);
                        return Promise.resolve();
                    },
                },
                configurable: true,
            });
        });

        await page.goto(origin);
        await page.locator('#task-card-T1 [data-card-control="inspect"]').click();
        await page.locator('#active-phase-preview h1').waitFor({ state: 'visible' });

        // 1. Completed `requirement` tab defaults to rendered Markdown preview, with <pre> hidden.
        assert.equal(await page.locator('#active-phase-preview').isVisible(), true);
        assert.equal(await page.locator('#active-terminal-text').isVisible(), false);
        assert.equal((await page.locator('#active-phase-preview h1').textContent()).trim(), 'Requirement Specification');
        assert.equal(await page.locator('#active-phase-preview li').count(), 2);
        assert.equal(await page.locator('#active-phase-preview code').textContent(), 'raw source');

        // 2. Hostile HTML/JS in phase output is strictly sanitised.
        assert.equal(await page.evaluate(() => window.__xssPhase), undefined);
        assert.equal(await page.locator('#active-phase-preview script').count(), 0);
        assert.equal(await page.locator('#active-phase-preview img').count(), 0);
        assert.equal(await page.locator('#active-phase-preview a[href^="javascript:"]').count(), 0);
        const linkCount = await page.locator('#active-phase-preview a').count();
        if (linkCount > 0) {
            const linkHref = await page.locator('#active-phase-preview a').first().getAttribute('href');
            assert.equal(linkHref, null, 'javascript: link must be stripped');
        }
        assert.match(await page.locator('#active-phase-preview').textContent(), /Danger/);

        // 3. Copy in Preview mode copies the exact raw Markdown source.
        await page.locator('#inspector-phase-content button', { hasText: 'Copy' }).click();
        assert.equal((await page.evaluate(() => window.__copiedTexts.at(-1))), reqMarkdown);

        // 4. Toggle to Source shows exact raw Markdown in <pre>, and Copy still copies raw text.
        await page.locator('#phase-view-source-btn').click();
        assert.equal(await page.locator('#active-phase-preview').isVisible(), false);
        assert.equal(await page.locator('#active-terminal-text').isVisible(), true);
        assert.equal(await page.locator('#active-terminal-text').textContent(), reqMarkdown);
        await page.locator('#inspector-phase-content button', { hasText: 'Copy' }).click();
        assert.equal((await page.evaluate(() => window.__copiedTexts.at(-1))), reqMarkdown);

        // 5. Completed `design` tab defaults to Preview with rendered GFM table.
        await page.locator('#inspector-phase-tabs .phase-tab', { hasText: 'design' }).click();
        await page.locator('#active-phase-preview table').waitFor({ state: 'visible' });
        assert.equal(await page.locator('#active-phase-preview h2').textContent(), 'Technical Design');
        assert.equal(await page.locator('#active-phase-preview table td code').textContent(), 'selectInspectorPhase');

        // 6. Running `implement` tab defaults to Source (<pre>), while allowing toggle to Preview.
        await page.locator('#inspector-phase-tabs .phase-tab', { hasText: 'implement' }).click();
        assert.equal(await page.locator('#active-terminal-text').isVisible(), true);
        assert.equal(await page.locator('#active-phase-preview').isVisible(), false);
        await page.locator('#phase-view-preview-btn').click();
        assert.equal(await page.locator('#active-phase-preview').isVisible(), true);
        assert.equal(await page.locator('#active-phase-preview h1').textContent(), 'Not yet completed');
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
