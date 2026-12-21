'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const path = require('node:path');

const playwrightPath = process.env.PLAYWRIGHT_MODULE || 'playwright';
const { chromium } = require(playwrightPath);

const html = fs.readFileSync(path.resolve('board.html'), 'utf8');

let settingsState = {
    theme: 'dark',
    parallelism: 2,
    provider: 'claude',
    available_providers: [
        { id: 'gemini', name: 'Gemini (Antigravity agy)', binary: 'agy', accessible: true, resolved_path: '/usr/bin/agy' },
        { id: 'claude', name: 'Claude (Claude Code)', binary: 'claude', accessible: true, resolved_path: '/usr/bin/claude' },
        { id: 'openai', name: 'OpenAI (Codex CLI)', binary: 'codex', accessible: true, resolved_path: '/usr/bin/codex' },
    ],
    active_slots: 0,
    slots: [],
    provider_settings: {},
    provider_args: {
        claude: '--effort medium',
    },
    archive_days: 3,
    auto_archive: true,
};

function readBody(req) {
    return new Promise(resolve => {
        const chunks = [];
        req.on('data', c => chunks.push(c));
        req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')));
    });
}

function startServer() {
    const server = http.createServer(async (req, res) => {
        const url = new URL(req.url, 'http://127.0.0.1');
        if (url.pathname === '/' || url.pathname === '/index.html') {
            res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
            res.end(html);
            return;
        }
        if (url.pathname.startsWith('/assets/')) {
            res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
            res.end('');
            return;
        }
        if (url.pathname === '/api/health') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify({ service: 'fixture', status: 'ok' }));
            return;
        }
        if (url.pathname === '/api/tasks' || url.pathname === '/api/bin') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify([]));
            return;
        }
        if (url.pathname === '/api/settings' && req.method === 'GET') {
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(settingsState));
            return;
        }
        if (url.pathname === '/api/settings' && req.method === 'POST') {
            const payload = JSON.parse(await readBody(req));
            const args = payload.provider_args || {};
            for (const [prov, raw] of Object.entries(args)) {
                const quotes = (raw.match(/"/g) || []).length;
                if (quotes % 2 !== 0) {
                    res.writeHead(400, { 'Content-Type': 'application/json' });
                    res.end(JSON.stringify({ error: `Invalid CLI arguments for '${prov}': unclosed double quote in provider CLI arguments` }));
                    return;
                }
            }
            settingsState = {
                ...settingsState,
                theme: payload.theme || settingsState.theme,
                parallelism: payload.parallelism || settingsState.parallelism,
                provider: payload.provider || settingsState.provider,
                provider_settings: payload.provider_settings || {},
                provider_args: args,
                archive_days: payload.archive_days || settingsState.archive_days,
                auto_archive: payload.auto_archive !== false,
            };
            res.writeHead(200, { 'Content-Type': 'application/json' });
            res.end(JSON.stringify(settingsState));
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

async function run() {
    const { server, origin } = await startServer();
    const browser = await chromium.launch({ headless: true });
    try {
        const page = await browser.newPage({ viewport: { width: 1280, height: 850 } });
        await page.goto(origin);

        // 1. Open settings modal and verify existing provider_args populate cleanly.
        await page.locator('button[title="Settings & Concurrency"]').click();
        const claudeInput = page.locator('.provider-arg-input[data-provider="claude"]');
        await claudeInput.waitFor({ state: 'visible' });
        assert.equal(await claudeInput.inputValue(), '--effort medium');

        // 2. Submit malformed unclosed quote -> modal stays open and inline error banner shows reason.
        await claudeInput.fill('--label "unclosed');
        await page.locator('#settings-form button[type="submit"]').click();
        const errBanner = page.locator('#settings-error-banner');
        await errBanner.waitFor({ state: 'visible' });
        assert.match(await errBanner.textContent(), /unclosed double quote/);
        assert.equal(
            await page.locator('#settings-modal').evaluate(el => el.classList.contains('open')),
            true,
            'modal must stay open on validation error'
        );

        // 3. Submit valid quoted arguments for claude and openai -> saves & persists across reopen.
        await claudeInput.fill('--effort high --label "strict mode"');
        await page.locator('.provider-arg-input[data-provider="openai"]').fill('-c effort="high"');
        await page.locator('#settings-form button[type="submit"]').click();
        await page.locator('#settings-modal').waitFor({ state: 'hidden' });

        await page.locator('button[title="Settings & Concurrency"]').click();
        await claudeInput.waitFor({ state: 'visible' });
        assert.equal(await claudeInput.inputValue(), '--effort high --label "strict mode"');
        assert.equal(
            await page.locator('.provider-arg-input[data-provider="openai"]').inputValue(),
            '-c effort="high"'
        );
    } finally {
        await browser.close();
        server.close();
    }
}

run().catch(err => {
    console.error(err);
    process.exit(1);
});
