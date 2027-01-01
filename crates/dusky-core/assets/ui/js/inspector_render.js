        function formatDurationMs(ms) {
            if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return '0s';
            if (ms < 1000) return Math.round(ms) + 'ms';
            if (ms < 60000) return (ms / 1000).toFixed(1) + 's';
            const totalSecs = Math.floor(ms / 1000);
            if (totalSecs < 3600) {
                return Math.floor(totalSecs / 60) + 'm ' + (totalSecs % 60) + 's';
            }
            const hours = Math.floor(totalSecs / 3600);
            const mins = Math.floor((totalSecs % 3600) / 60);
            return hours + 'h ' + mins + 'm';
        }

        function normalizeInspectorStageName(phase) {
            if (!phase || typeof phase !== 'string') return '';
            let name = phase.trim().toLowerCase();
            if (name === 'commit') name = 'git-commit';
            if (name === 'impl') name = 'implement';
            if (name === 'req') name = 'requirement';
            return name;
        }

        function normalizeStepStatus(raw, entry) {
            let st = (raw || '').toString().toLowerCase().trim();
            if (st === 'completed' || st === 'passed' || st === 'pass') st = 'complete';
            else if (st === 'fail' || st === 'error') st = 'failed';
            else if (st === 'in_progress' || st === 'active') st = 'running';
            if (entry) {
                const verdict = (entry.verdict || '').toString().toUpperCase().trim();
                if (verdict === 'FAIL') return 'failed';
                if ((!st || st === 'running') && (entry.completed_at || entry.completed)) {
                    return 'complete';
                }
            }
            return st || 'pending';
        }

        function formatStepDuration(status, durationMs, startedRaw, finishedRaw, nowMs) {
            if (status === 'pending' || status === 'skipped') return '-';
            if (typeof durationMs === 'number' && Number.isFinite(durationMs) && durationMs >= 0) {
                return formatDurationMs(durationMs);
            }
            const startMs = typeof startedRaw === 'string' && startedRaw.trim() ? Date.parse(startedRaw) : NaN;
            const endMs = typeof finishedRaw === 'string' && finishedRaw.trim() ? Date.parse(finishedRaw) : NaN;
            if (Number.isFinite(startMs) && Number.isFinite(endMs) && endMs >= startMs) {
                return formatDurationMs(endMs - startMs);
            }
            if (status === 'running' && Number.isFinite(startMs) && Number.isFinite(nowMs) && nowMs >= startMs) {
                return formatDurationMs(nowMs - startMs);
            }
            return '-';
        }

        function getStageActionPolicy(row, lastNonPendingIdx) {
            if (!row || row.stage === 'task' || row.rawStatus === 'pending' || row.rawStatus === 'skipped') {
                return { canPass: false, canFail: false, canRerun: false };
            }
            if (row.idx !== lastNonPendingIdx) {
                return { canPass: false, canFail: false, canRerun: false };
            }
            if (row.rawStatus === 'failed' || row.rawStatus === 'running') {
                return { canPass: true, canFail: true, canRerun: true };
            }
            if (row.rawStatus === 'complete') {
                if (row.stage === 'git-commit') {
                    return { canPass: false, canFail: false, canRerun: false };
                }
                return { canPass: false, canFail: true, canRerun: true };
            }
            return { canPass: false, canFail: false, canRerun: false };
        }

        let diagramSequence = 0;
        if (window.mermaid) mermaid.initialize({
            startOnLoad: false, securityLevel: 'strict', suppressErrorRendering: true, htmlLabels: false,
            deterministicIds: true, deterministicIDSeed: 'dusky',
            flowchart: { htmlLabels: false },
            secure: ['secure', 'securityLevel', 'startOnLoad', 'maxTextSize', 'maxEdges', 'suppressErrorRendering', 'htmlLabels', 'flowchart']
        });

        function restrictMarkdownLinksToNavigableUrls(container) {
            container.querySelectorAll('a').forEach(a => {
                const href = a.getAttribute('href') || '';
                if (!/^(https?:|mailto:|#)/i.test(href)) a.removeAttribute('href');
                a.setAttribute('rel', 'noopener noreferrer');
            });
        }

        function replaceEmbeddedImagesWithAltLabels(container) {
            container.querySelectorAll('img').forEach(img => {
                const label = document.createElement('span');
                label.textContent = img.alt || 'Image';
                img.replaceWith(label);
            });
        }

        async function renderMarkdown(container, source) {
            if (!window.marked || !window.DOMPurify) {
                container.textContent = source;
                return;
            }
            if (container.classList && typeof container.classList.add === 'function') {
                container.classList.add('markdown-body');
            } else {
                container.className = 'markdown-body';
            }
            container.innerHTML = DOMPurify.sanitize(marked.parse(source, {gfm:true, breaks:false}), {USE_PROFILES: {html:true}});
            restrictMarkdownLinksToNavigableUrls(container);
            replaceEmbeddedImagesWithAltLabels(container);
            if (!window.mermaid) return;
            for (const code of container.querySelectorAll('pre > code.language-mermaid')) {
                try {
                    const diagram = await mermaid.render('dusky-diagram-' + (++diagramSequence), code.textContent);
                    const rendered = document.createElement('div');
                    rendered.innerHTML = DOMPurify.sanitize(diagram.svg, {USE_PROFILES: {svg:true, svgFilters:true}});
                    code.parentElement.replaceWith(rendered);
                } catch (err) {
                    const message = document.createElement('p');
                    message.textContent = 'Diagram could not be rendered; source is shown below.';
                    code.parentElement.before(message);
                }
            }
        }

        function formatArtifactTimestamp(ms) {
            if (!ms || ms <= 0) return '';
            try {
                const d = new Date(ms);
                if (isNaN(d.getTime())) return '';
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                    hour: '2-digit',
                    minute: '2-digit',
                    second: '2-digit',
                }).format(d);
            } catch (e) {
                return '';
            }
        }

        function getArtifactStageRank(f) {
            const p = (f.path || '').toLowerCase();
            if (p.includes('requirement')) return 10;
            if (p.includes('audit') || p.includes('observation') || p.includes('constraint')) return 15;
            if (p.includes('research') || p.includes('strategy')) return 20;
            if (p.includes('voting') || p.includes('plan') || p.includes('decision')) return 25;
            if (p.includes('design')) return 30;
            if (p.includes('phase-') || p.includes('implement')) return 40;
            if (p.includes('validation')) return 45;
            if (p.includes('verify')) return 50;
            if (p.includes('review')) return 60;
            if (p.includes('ac.md') || p.includes('dod.md')) return 70;
            if (p.includes('commentary')) return 75;
            return 80;
        }

        function compareArtifactsByOrder(a, b, mode) {
            const ma = (a.modified_ms && a.modified_ms > 0) ? a.modified_ms : 0;
            const mb = (b.modified_ms && b.modified_ms > 0) ? b.modified_ms : 0;
            const ra = getArtifactStageRank(a);
            const rb = getArtifactStageRank(b);
            if (mode === 'stage') {
                if (ra !== rb) return ra - rb;
                if (ma !== mb) return ma - mb;
                return (a.path || '').localeCompare(b.path || '');
            }
            if (ma > 0 && mb > 0 && ma !== mb) {
                return mode === 'desc' ? (mb - ma) : (ma - mb);
            }
            if (ra !== rb) {
                return mode === 'desc' ? (rb - ra) : (ra - rb);
            }
            return (a.path || '').localeCompare(b.path || '');
        }

        function toggleAllArtifactsAccordion() {
            const cards = document.querySelectorAll('#inspector-artifacts .artifact-card');
            if (!cards.length) return;
            const hasCollapsed = Array.from(cards).some(c => c.classList.contains('collapsed'));
            cards.forEach(c => {
                if (hasCollapsed) {
                    c.classList.remove('collapsed');
                    const h = c.querySelector('.artifact-card-header');
                    if (h) h.setAttribute('aria-expanded', 'true');
                } else {
                    c.classList.add('collapsed');
                    const h = c.querySelector('.artifact-card-header');
                    if (h) h.setAttribute('aria-expanded', 'false');
                }
            });
            updateToggleAllArtifactsButton();
        }

        function updateToggleAllArtifactsButton() {
            const btn = document.getElementById('btn-toggle-all-artifacts');
            if (!btn) return;
            const cards = document.querySelectorAll('#inspector-artifacts .artifact-card');
            if (!cards.length) {
                btn.style.display = 'none';
                return;
            }
            btn.style.display = 'inline-flex';
            const hasCollapsed = Array.from(cards).some(c => c.classList.contains('collapsed'));
            const label = hasCollapsed ? 'Expand all task files' : 'Collapse all task files';
            btn.title = label;
            btn.setAttribute('aria-label', label);
            btn.innerHTML = hasCollapsed
                ? '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="7 13 12 18 17 13"/><polyline points="7 6 12 11 17 6"/></svg>'
                : '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="17 11 12 6 7 11"/><polyline points="17 18 12 13 7 18"/></svg>';
        }

        function renderInspectorArtifactsList() {
            const container = document.getElementById('inspector-artifacts');
            if (!container) return;
            container.replaceChildren();
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            if (!files.length) {
                container.textContent = 'No task files recorded yet.';
                updateToggleAllArtifactsButton();
                return;
            }

            const sortSelect = document.getElementById('artifact-sort-order');
            const sortMode = sortSelect ? sortSelect.value : 'asc';
            const isMd = f => /\.(md|markdown)$/i.test(f.path || '');
            const mdFiles = files.filter(isMd).slice().sort((a, b) => compareArtifactsByOrder(a, b, sortMode));
            const otherFiles = files.filter(f => !isMd(f)).slice().sort((a, b) => compareArtifactsByOrder(a, b, sortMode));

            mdFiles.forEach((file, idx) => {
                const num = idx + 1;
                const card = document.createElement('div');
                card.className = 'artifact-card';

                const shouldCollapseByDefault = idx > 0;
                if (shouldCollapseByDefault) {
                    card.classList.add('collapsed');
                }

                const header = document.createElement('div');
                header.className = 'artifact-card-header';
                header.setAttribute('role', 'button');
                header.setAttribute('tabindex', '0');
                header.setAttribute('aria-expanded', shouldCollapseByDefault ? 'false' : 'true');
                header.title = 'Click to open or collapse';

                const tsStr = formatArtifactTimestamp(file.modified_ms);
                const tsBadgeHtml = tsStr
                    ? '<span class="artifact-time" title="File created / last updated timestamp">🕒 ' + escapeHtml(tsStr) + '</span>'
                    : '';

                const chevronSvg = '<svg class="artifact-accordion-chevron ui-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="6 9 12 15 18 9"></polyline></svg>';

                const titleSpan = document.createElement('div');
                titleSpan.style.cssText = 'display:flex; align-items:center; gap:0.5rem; font-weight:600; flex-wrap:wrap;';
                titleSpan.innerHTML = chevronSvg + '<span class="artifact-badge-num" title="Toggle section #' + num + '">#' + num + '</span> <span>' + escapeHtml(file.path) + '</span> ' + tsBadgeHtml;

                const toggleAccordion = () => {
                    const isCollapsed = card.classList.toggle('collapsed');
                    header.setAttribute('aria-expanded', isCollapsed ? 'false' : 'true');
                    updateToggleAllArtifactsButton();
                };

                header.onclick = (e) => {
                    if (e.target.closest('button') || e.target.closest('a')) return;
                    toggleAccordion();
                };

                header.onkeydown = (e) => {
                    if (e.key === 'Enter' || e.key === ' ') {
                        if (e.target.closest('button')) return;
                        e.preventDefault();
                        toggleAccordion();
                    }
                };

                const actions = document.createElement('div');
                actions.style.cssText = 'display:flex; gap:0.35rem; align-items:center;';
                actions.onclick = (e) => e.stopPropagation();

                const btnPreview = document.createElement('button');
                btnPreview.type = 'button';
                btnPreview.className = 'btn-card-action btn-secondary icon-action-btn';
                btnPreview.title = 'Preview rendered Markdown';
                btnPreview.setAttribute('aria-label', 'Preview');
                btnPreview.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg>';

                const btnSource = document.createElement('button');
                btnSource.type = 'button';
                btnSource.className = 'btn-card-action btn-secondary icon-action-btn';
                btnSource.title = 'View raw source';
                btnSource.setAttribute('aria-label', 'Source');
                btnSource.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>';

                const btnCopy = document.createElement('button');
                btnCopy.type = 'button';
                btnCopy.className = 'btn-card-action btn-secondary icon-action-btn';
                btnCopy.title = 'Copy file contents';
                btnCopy.setAttribute('aria-label', 'Copy');
                btnCopy.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>';
                btnCopy.onclick = (e) => {
                    e.stopPropagation();
                    navigator.clipboard.writeText(file.content)
                        .then(() => showToast('Copied ' + file.path, false))
                        .catch(() => showToast('Failed to copy', true));
                };

                actions.append(btnPreview, btnSource, btnCopy);
                header.append(titleSpan, actions);

                const body = document.createElement('div');
                body.className = 'artifact-body';

                const preview = document.createElement('div');
                const source = document.createElement('pre');
                source.className = 'terminal-block';
                source.textContent = file.content;
                source.hidden = true;

                renderMarkdown(preview, file.content);

                btnPreview.onclick = (e) => {
                    e.stopPropagation();
                    if (card.classList.contains('collapsed')) {
                        card.classList.remove('collapsed');
                        header.setAttribute('aria-expanded', 'true');
                        updateToggleAllArtifactsButton();
                    }
                    preview.hidden = false;
                    source.hidden = true;
                    btnPreview.style.background = 'var(--accent)';
                    btnPreview.style.color = 'var(--bg-base)';
                    btnSource.style.background = '';
                    btnSource.style.color = '';
                };
                btnSource.onclick = (e) => {
                    e.stopPropagation();
                    if (card.classList.contains('collapsed')) {
                        card.classList.remove('collapsed');
                        header.setAttribute('aria-expanded', 'true');
                        updateToggleAllArtifactsButton();
                    }
                    preview.hidden = true;
                    source.hidden = false;
                    btnSource.style.background = 'var(--accent)';
                    btnSource.style.color = 'var(--bg-base)';
                    btnPreview.style.background = '';
                    btnPreview.style.color = '';
                };

                btnPreview.style.background = 'var(--accent)';
                btnPreview.style.color = 'var(--bg-base)';

                const footerCollapse = document.createElement('div');
                footerCollapse.style.cssText = 'display:flex; justify-content:flex-end; padding:0.4rem 0.75rem; border-top:1px dashed var(--border); margin-top:0.75rem;';
                const btnBottomCollapse = document.createElement('button');
                btnBottomCollapse.type = 'button';
                btnBottomCollapse.className = 'btn-card-action btn-secondary icon-action-btn';
                btnBottomCollapse.title = 'Collapse section #' + num;
                btnBottomCollapse.setAttribute('aria-label', 'Collapse section #' + num);
                btnBottomCollapse.innerHTML = '<svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="18 15 12 9 6 15"/></svg>';
                btnBottomCollapse.onclick = (e) => {
                    e.stopPropagation();
                    toggleAccordion();
                    header.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
                };
                footerCollapse.append(btnBottomCollapse);

                body.append(preview, source, footerCollapse);
                card.append(header, body);
                container.append(card);
            });

            updateToggleAllArtifactsButton();

            if (otherFiles.length > 0) {
                const otherSection = document.createElement('details');
                otherSection.style.marginTop = '1rem';
                const otherSummary = document.createElement('summary');
                otherSummary.textContent = 'Other workspace files (' + otherFiles.length + ')';
                otherSection.append(otherSummary);
                otherFiles.forEach(file => {
                    const sub = document.createElement('div');
                    sub.style.cssText = 'margin:0.5rem 0; border:1px solid var(--border); border-radius:6px; padding:0.5rem;';
                    const title = document.createElement('div');
                    title.style.cssText = 'display:flex; justify-content:space-between; align-items:center; font-weight:600; font-size:0.75rem; margin-bottom:0.25rem;';
                    const tsStr = formatArtifactTimestamp(file.modified_ms);
                    title.innerHTML = '<span>' + escapeHtml(file.path) + '</span>' +
                        (tsStr ? '<span class="artifact-time">🕒 ' + escapeHtml(tsStr) + '</span>' : '');
                    const pre = document.createElement('pre');
                    pre.className = 'terminal-block';
                    pre.textContent = file.content;
                    sub.append(title, pre);
                    otherSection.append(sub);
                });
                container.append(otherSection);
            }
        }

        function parseStatusLogContent(raw) {
            const map = {};
            if (!raw || typeof raw !== 'string') return map;
            let currentStage = null;
            raw.split(/\r?\n/).forEach(line => {
                const trimmed = line.replace(/\s+$/, '');
                if (!trimmed || trimmed.trimStart().startsWith('#')) return;
                if (!/^\s/.test(line) && trimmed.endsWith(':')) {
                    let name = trimmed.slice(0, -1).trim().toLowerCase();
                    if (name === 'commit') name = 'git-commit';
                    if (name === 'impl') name = 'implement';
                    if (name === 'req') name = 'requirement';
                    currentStage = name;
                    if (!map[currentStage]) map[currentStage] = {};
                    return;
                }
                if (currentStage) {
                    const idx = trimmed.indexOf(':');
                    if (idx > 0) {
                        const k = trimmed.slice(0, idx).trim().toLowerCase();
                        const v = trimmed.slice(idx + 1).trim().replace(/^["']|["']$/g, '');
                        map[currentStage][k] = v;
                    }
                }
            });
            return map;
        }

        function formatIsoTimestamp(isoStr) {
            if (!isoStr || typeof isoStr !== 'string') return '-';
            const s = isoStr.trim();
            if (!s) return '-';
            if (/^\d{4}-\d{2}-\d{2}$/.test(s)) return s;
            const d = new Date(s);
            if (Number.isNaN(d.getTime())) {
                return s.replace('T', ' ').replace(/\.\d+Z$/, 'Z');
            }
            try {
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                    hour: '2-digit',
                    minute: '2-digit',
                    second: '2-digit',
                }).format(d);
            } catch (e) {
                return d.toLocaleString();
            }
        }

        function formatLocalDate(isoStr) {
            if (!isoStr || typeof isoStr !== 'string') return '';
            const s = isoStr.trim();
            if (!s) return '';
            const d = new Date(s.length === 10 ? (s + 'T00:00:00') : s);
            if (Number.isNaN(d.getTime())) return s.substring(0, 10);
            try {
                return new Intl.DateTimeFormat(undefined, {
                    year: 'numeric',
                    month: 'short',
                    day: '2-digit',
                }).format(d);
            } catch (e) {
                return d.toLocaleDateString();
            }
        }

        function computeInspectorStepRows() {
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            const statusLogFile = files.find(f => {
                const p = (f.path || '').toLowerCase();
                return p === 'status.log' || p.endsWith('/status.log');
            });
            const statusMap = statusLogFile ? parseStatusLogContent(statusLogFile.content) : {};

            const logsByStage = {};
            if (Array.isArray(currentInspectorLogs)) {
                currentInspectorLogs.forEach(l => {
                    if (l && l.phase) {
                        const p = normalizeInspectorStageName(l.phase);
                        if (p) logsByStage[p] = l;
                    }
                });
            }
            if (currentInspectorAnalytics && Array.isArray(currentInspectorAnalytics.phase_timings)) {
                currentInspectorAnalytics.phase_timings.forEach(pt => {
                    if (pt && pt.phase) {
                        const p = normalizeInspectorStageName(pt.phase);
                        if (p && !logsByStage[p]) logsByStage[p] = pt;
                    }
                });
            }

            const hasTriage = Boolean(statusMap['triage'] || logsByStage['triage'] || liveInspectorPhaseUpdates['triage']);
            const hasDecompose = Boolean(statusMap['decompose'] || logsByStage['decompose'] || liveInspectorPhaseUpdates['decompose']);
            const hasResearch = Boolean(statusMap['research'] || logsByStage['research'] || liveInspectorPhaseUpdates['research']);
            const hasObservation = Boolean(statusMap['observation'] || logsByStage['observation'] || liveInspectorPhaseUpdates['observation']);
            const standardOrder = ['task'];
            if (hasTriage) standardOrder.push('triage');
            if (hasDecompose) standardOrder.push('decompose');
            standardOrder.push('requirement');
            if (hasResearch) standardOrder.push('research');
            standardOrder.push('design', 'implement', 'verify', 'review');
            if (hasObservation) standardOrder.push('observation');
            standardOrder.push('git-commit');
            const extraStages = Object.keys(statusMap)
                .concat(Object.keys(logsByStage))
                .concat(Object.keys(liveInspectorPhaseUpdates))
                .filter((st, idx, arr) => st && !standardOrder.includes(st) && arr.indexOf(st) === idx);
            const insertIdx = standardOrder.indexOf('verify');
            const allStages = standardOrder.slice(0, insertIdx).concat(extraStages).concat(standardOrder.slice(insertIdx));

            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const normInspectorCode = String(currentInspectorTask || '').toUpperCase();
            const taskObj = (currentInspectorRepoId
                ? allTasks.find(t => String(t.code || '').toUpperCase() === normInspectorCode && String(t.repo_id || '') === String(currentInspectorRepoId))
                : null)
                || allTasks.find(t => String(t.code || '').toUpperCase() === normInspectorCode);
            const activeStageByStatus = {
                REQUIREMENT_IN_PROGRESS: 'requirement',
                RESEARCH_IN_PROGRESS: 'research',
                DESIGN_IN_PROGRESS: 'design',
                IMPLEMENT_IN_PROGRESS: 'implement',
                VERIFY_IN_PROGRESS: 'verify',
                REVIEW_IN_PROGRESS: 'review',
                OBSERVATION_IN_PROGRESS: 'observation',
                COMMIT_IN_PROGRESS: 'git-commit',
            };
            const currentStatusKey = String((taskObj && taskObj.status) || '').trim().toUpperCase();
            const activeStageFromTaskStatus = activeStageByStatus[currentStatusKey] || null;
            const nowMs = Date.now();
            let prevFinished = taskObj && taskObj.started_at ? taskObj.started_at : null;

            const rows = allStages.map((stage, idx) => {
                const slEntry = statusMap[stage] || {};
                const logEntry = logsByStage[stage] || {};
                const liveEntry = liveInspectorPhaseUpdates[stage] || null;

                const slStatus = slEntry.status ? normalizeStepStatus(slEntry.status, slEntry) : null;
                const logStatus = (logEntry.status || logEntry.completed_at || logEntry.verdict)
                    ? normalizeStepStatus(logEntry.status, logEntry)
                    : null;
                const liveStatus = liveEntry ? normalizeStepStatus(liveEntry.status, liveEntry) : null;

                let rawStatus;
                if (liveStatus) {
                    rawStatus = liveStatus;
                } else if (slStatus && slStatus !== 'pending') {
                    rawStatus = slStatus;
                } else if (logStatus === 'running') {
                    rawStatus = 'running';
                } else if (activeStageFromTaskStatus === stage) {
                    rawStatus = 'running';
                } else {
                    rawStatus = slStatus || logStatus || 'pending';
                }

                const primaryLog = liveEntry || logEntry;
                let startedRaw = (liveEntry && liveEntry.started_at) || slEntry.started || slEntry.started_at || logEntry.started_at || null;
                let finishedRaw = (liveEntry && liveEntry.completed_at) || slEntry.completed || slEntry.completed_at || logEntry.completed_at || null;
                if (stage === 'task') {
                    const taskTimestamps = resolveTaskStartStageTimestamps(taskObj, rawStatus);
                    startedRaw = taskTimestamps.startedRaw;
                    finishedRaw = taskTimestamps.finishedRaw;
                } else if (!startedRaw && rawStatus === 'complete' && prevFinished) {
                    startedRaw = prevFinished;
                }
                if (rawStatus === 'pending' || rawStatus === 'running') {
                    finishedRaw = null;
                }
                if (startedRaw && finishedRaw) {
                    const sMs = Date.parse(startedRaw);
                    const fMs = Date.parse(finishedRaw);
                    if (!Number.isNaN(sMs) && !Number.isNaN(fMs) && fMs < sMs) {
                        finishedRaw = startedRaw;
                    }
                }
                if (finishedRaw) {
                    prevFinished = finishedRaw;
                }

                const durationMs = (rawStatus !== 'pending' && rawStatus !== 'running' && primaryLog && typeof primaryLog.duration_ms === 'number')
                    ? primaryLog.duration_ms
                    : null;
                const durationText = formatStepDuration(rawStatus, durationMs, startedRaw, finishedRaw, nowMs);
                const verdictVal = (liveEntry && liveEntry.verdict) || slEntry.verdict || logEntry.verdict || '';
                const commitVal = slEntry.commit || '';
                const rawProvider = (liveEntry && liveEntry.provider)
                    || logEntry.provider
                    || slEntry.agent
                    || slEntry.provider
                    || '';
                const agentProvider = isPlaceholderAgentProvider(rawProvider) ? '' : String(rawProvider).trim();
                const agentModel = String(
                    (liveEntry && liveEntry.model)
                    || logEntry.model
                    || slEntry.model
                    || ''
                ).trim();

                return {
                    idx,
                    stage,
                    rawStatus,
                    startedRaw,
                    finishedRaw,
                    durationText,
                    verdictVal,
                    commitVal,
                    agentProvider,
                    agentModel,
                };
            });

            let highestProgressedIdx = -1;
            rows.forEach(row => {
                if (row.stage !== 'task' && (row.rawStatus === 'complete' || row.rawStatus === 'failed' || row.rawStatus === 'running' || row.rawStatus === 'skipped')) {
                    highestProgressedIdx = Math.max(highestProgressedIdx, row.idx);
                }
            });
            const taskStatusUpper = String((taskObj && taskObj.status) || '').trim().toUpperCase();
            const taskMovedBeyondCreated = Boolean(
                highestProgressedIdx > 0
                || (taskObj && taskObj.started_at)
                || (taskStatusUpper && taskStatusUpper !== 'PENDING' && taskStatusUpper !== 'TASK_CREATED')
            );
            rows.forEach(row => {
                if (row.stage === 'task' && row.rawStatus === 'pending' && taskMovedBeyondCreated) {
                    row.rawStatus = 'complete';
                    if (taskObj && taskObj.started_at) {
                        row.startedRaw = taskObj.started_at;
                        row.finishedRaw = taskObj.started_at;
                    }
                    row.durationText = formatStepDuration(row.rawStatus, 0, row.startedRaw, row.finishedRaw, nowMs);
                }
                if (row.stage === 'requirement' && row.rawStatus === 'pending' && highestProgressedIdx > row.idx) {
                    row.rawStatus = 'complete';
                }
                if (row.rawStatus === 'complete' && !row.verdictVal) {
                    if (row.stage === 'task' || row.stage === 'requirement' || row.idx < highestProgressedIdx) {
                        row.verdictVal = 'PASS';
                    }
                }
            });

            let lastNonPendingIdx = -1;
            rows.forEach(row => {
                if (row.stage !== 'task' && (row.rawStatus === 'complete' || row.rawStatus === 'failed' || row.rawStatus === 'running')) {
                    lastNonPendingIdx = row.idx;
                }
            });
            return { rows, lastNonPendingIdx };
        }

        function collectFallbackAgentHistoryFromStatusLog() {
            const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
            const statusLogFile = files.find(f => {
                const p = (f.path || '').toLowerCase();
                return p === 'status.log' || p.endsWith('/status.log');
            });
            const statusMap = statusLogFile ? parseStatusLogContent(statusLogFile.content) : {};
            const entries = [];
            const taskMeta = statusMap['task'] || {};
            if (taskMeta.agent_history) {
                String(taskMeta.agent_history).split(';').forEach(tok => {
                    const clean = tok.trim();
                    const colon = clean.indexOf(':');
                    if (colon <= 0) return;
                    const phase = clean.slice(0, colon).trim();
                    const rest = clean.slice(colon + 1).trim();
                    const atIdx = rest.indexOf('@');
                    const provider = (atIdx >= 0 ? rest.slice(0, atIdx) : rest).trim();
                    const model = atIdx >= 0 ? rest.slice(atIdx + 1).trim() : '';
                    if (isPlaceholderAgentProvider(provider)) return;
                    const prev = entries[entries.length - 1];
                    if (prev && prev.run_id === 'prior-cli-run' && prev.provider === provider && (prev.model || '') === model) {
                        if (!prev.phases.includes(phase)) prev.phases.push(phase);
                    } else {
                        entries.push({
                            run_id: 'prior-cli-run',
                            provider,
                            model: model || null,
                            status: 'rolled_back',
                            started_at: '',
                            duration_ms: null,
                            phases: [phase],
                        });
                    }
                });
            }
            const orderedStages = ['requirement', 'research', 'design', 'implement', 'verify', 'review', 'observation', 'git-commit'];
            orderedStages.forEach(st => {
                const rec = statusMap[st];
                if (!rec) return;
                const provider = String(rec.agent || rec.provider || '').trim();
                if (isPlaceholderAgentProvider(provider)) return;
                const model = String(rec.model || '').trim();
                const prev = entries[entries.length - 1];
                if (prev && prev.run_id === 'status-log' && prev.provider === provider && (prev.model || '') === model) {
                    if (!prev.phases.includes(st)) prev.phases.push(st);
                } else {
                    entries.push({
                        run_id: 'status-log',
                        provider,
                        model: model || null,
                        status: rec.status || 'complete',
                        started_at: rec.completed || '',
                        duration_ms: null,
                        phases: [st],
                    });
                }
            });
            return entries;
        }

        function selectInspectorRunHistory(runId) {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            const sessionId = inspectorSessionId;
            currentInspectorSelectedRunId = runId || null;
            const suffix = currentInspectorSelectedRunId
                ? ('/logs?run_id=' + encodeURIComponent(currentInspectorSelectedRunId))
                : '/logs';
            duskyFetch(taskApiUrl(code, suffix))
                .then(r => r.ok ? r.json() : Promise.reject(new Error('Unable to load run logs')))
                .then(logs => {
                    if (!isCurrentInspectorSession(sessionId, code)) return;
                    currentInspectorLogs = Array.isArray(logs) ? logs : [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorAgentHistory();
                    renderInspectorTabs();
                    const entries = getInspectorPhaseEntries();
                    if (entries.length > 0) {
                        selectInspectorPhase(0);
                    }
                })
                .catch(err => {
                    showToast(err.message || 'Failed to switch run logs', true);
                });
        }

        function renderInspectorAgentHistory() {
            const pillEl = document.getElementById('inspector-agents-pill');
            const panelEl = document.getElementById('inspector-agent-history-panel');

            const apiHistory = (currentInspectorAnalytics && Array.isArray(currentInspectorAnalytics.agent_history))
                ? currentInspectorAnalytics.agent_history.filter(h => h && !isPlaceholderAgentProvider(h.provider))
                : [];
            const history = apiHistory.length > 0 ? apiHistory : collectFallbackAgentHistoryFromStatusLog();

            const distinctShort = [];
            const distinctFull = [];
            history.forEach(entry => {
                const p = String(entry.provider || '').trim();
                const full = formatInspectorAgentLabel(p, entry.model);
                if (p && !distinctShort.includes(p)) distinctShort.push(p);
                if (full && !distinctFull.includes(full)) distinctFull.push(full);
            });

            if (pillEl) {
                if (distinctFull.length === 0) {
                    pillEl.hidden = true;
                } else {
                    pillEl.hidden = false;
                    if (distinctFull.length === 1) {
                        pillEl.textContent = 'Agent: ' + distinctFull[0];
                    } else {
                        pillEl.textContent = 'Agents: ' + distinctShort.join(' → ');
                    }
                    pillEl.title = 'Agent execution history: ' + distinctFull.join(' → ');
                }
            }

            if (!panelEl) return;
            if (history.length === 0) {
                panelEl.hidden = true;
                panelEl.innerHTML = '';
                return;
            }

            const inspectableRunIds = [];
            history.forEach(h => {
                const rid = String(h.run_id || '');
                if (rid && rid !== 'status-log' && rid !== 'prior-cli-run' && !inspectableRunIds.includes(rid)) {
                    inspectableRunIds.push(rid);
                }
            });
            const latestInspectableRunId = inspectableRunIds.length > 0
                ? inspectableRunIds[inspectableRunIds.length - 1]
                : null;
            const activeRunId = currentInspectorSelectedRunId || latestInspectableRunId;

            const chipsHtml = history.map((entry, idx) => {
                const label = formatInspectorAgentLabel(entry.provider, entry.model) || entry.provider;
                const phasesText = Array.isArray(entry.phases) && entry.phases.length > 0
                    ? entry.phases.join(', ')
                    : 'run';
                const statusLower = String(entry.status || '').toLowerCase();
                let statusColor = 'var(--text-dim)';
                if (statusLower === 'completed' || statusLower === 'complete') statusColor = '#10b981';
                else if (statusLower === 'failed' || statusLower === 'fail') statusColor = '#ef4444';
                else if (statusLower === 'running' || statusLower === 'in_progress') statusColor = 'var(--accent)';
                else if (statusLower === 'rolled_back') statusColor = '#f59e0b';

                const durPart = (typeof entry.duration_ms === 'number' && entry.duration_ms > 0)
                    ? (' · ' + formatDurationMs(entry.duration_ms))
                    : '';
                const tsPart = entry.started_at ? (' · ' + formatIsoTimestamp(entry.started_at)) : '';
                const rid = String(entry.run_id || '');
                const isInspectable = Boolean(rid && rid !== 'status-log' && rid !== 'prior-cli-run' && inspectableRunIds.length > 1);
                const isActive = Boolean(isInspectable && activeRunId === rid);
                const inner =
                    '<div class="agent-history-chip-top">' +
                        '<span style="color:var(--text-dim); font-size:0.68rem;">#' + (idx + 1) + '</span>' +
                        '<span>' + escapeHtml(label) + '</span>' +
                        '<span style="font-size:0.66rem; color:' + statusColor + '; text-transform:uppercase;">' + escapeHtml(entry.status || 'recorded') + '</span>' +
                    '</div>' +
                    '<div class="agent-history-chip-meta">' +
                        escapeHtml(phasesText + durPart + tsPart) +
                    '</div>';

                if (isInspectable) {
                    const targetArg = (rid === latestInspectableRunId) ? '' : rid;
                    return '<button type="button" class="agent-history-chip' + (isActive ? ' active' : '') + '" data-select-run-id="' + escapeHtml(targetArg) + '" title="View phase transcripts from run ' + escapeHtml(rid) + '">' + inner + '</button>';
                }
                return '<div class="agent-history-chip">' + inner + '</div>';
            }).join('');

            const resetBtnHtml = (currentInspectorSelectedRunId && latestInspectableRunId && currentInspectorSelectedRunId !== latestInspectableRunId)
                ? '<button type="button" class="btn-card-action btn-secondary" style="font-size:0.7rem; padding:0.15rem 0.5rem;" data-select-run-id="">Viewing historical run · Return to latest</button>'
                : '';

            panelEl.hidden = false;
            panelEl.innerHTML =
                '<div class="agent-history-header">' +
                    '<span class="agent-history-title">Agent Execution History (' + history.length + ')</span>' +
                    resetBtnHtml +
                '</div>' +
                '<div class="agent-history-list">' + chipsHtml + '</div>';

            panelEl.querySelectorAll('button[data-select-run-id]').forEach(btn => {
                btn.onclick = () => {
                    const target = btn.getAttribute('data-select-run-id') || null;
                    selectInspectorRunHistory(target);
                };
            });
        }

        function renderInspectorStepsTable() {
            const container = document.getElementById('inspector-steps-table-container');
            if (!container) return;

            updateInspectorStartDate(currentInspectorTask);
            renderInspectorAgentHistory();
            const { rows, lastNonPendingIdx } = computeInspectorStepRows();

            const rowsHtml = rows.map(row => {
                const { idx, stage, rawStatus, startedRaw, finishedRaw, durationText, verdictVal, commitVal, agentProvider, agentModel } = row;
                let pillStyle = 'background:rgba(148,163,184,0.16); color:var(--text-dim); border:1px solid rgba(148,163,184,0.3);';
                let statusIcon = '○';
                if (rawStatus === 'complete') {
                    pillStyle = 'background:rgba(16,185,129,0.16); color:#10b981; border:1px solid rgba(16,185,129,0.4);';
                    statusIcon = '✓';
                } else if (rawStatus === 'failed' || rawStatus === 'fail') {
                    pillStyle = 'background:rgba(239,68,68,0.16); color:#ef4444; border:1px solid rgba(239,68,68,0.4);';
                    statusIcon = '✕';
                } else if (rawStatus === 'running' || rawStatus === 'in_progress') {
                    pillStyle = 'background:rgba(56,189,248,0.18); color:var(--accent); border:1px solid rgba(56,189,248,0.45);';
                    statusIcon = '⚡';
                } else if (rawStatus === 'skipped') {
                    pillStyle = 'background:rgba(148,163,184,0.12); color:var(--text-dim); border:1px dashed var(--border);';
                    statusIcon = '↷';
                }

                let detailHtml = '-';
                if (verdictVal) {
                    const vUp = verdictVal.toUpperCase();
                    const vCol = vUp === 'PASS' ? '#10b981' : (vUp === 'FAIL' ? '#ef4444' : 'var(--text-dim)');
                    detailHtml = '<span style="font-weight:700; color:' + vCol + ';">' + escapeHtml(vUp) + '</span>';
                    if (commitVal && commitVal !== 'none') {
                        detailHtml += ' <code style="font-size:0.7rem; color:var(--text-dim);">(' + escapeHtml(commitVal) + ')</code>';
                    }
                } else if (commitVal && commitVal !== 'none') {
                    detailHtml = '<code style="font-size:0.72rem; color:var(--accent);">' + escapeHtml(commitVal) + '</code>';
                }

                const policy = getStageActionPolicy(row, lastNonPendingIdx);
                const actionButtons = [];
                if (policy.canPass) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#10b981; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="verdict" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" data-verdict="pass" title="Mark step passed">✓</button>');
                }
                if (policy.canFail) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="verdict" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" data-verdict="fail" title="Mark step failed / rollback">✕</button>');
                }
                if (policy.canRerun) {
                    actionButtons.push('<button type="button" class="btn-card-action btn-secondary" style="color:#f59e0b; padding:0.15rem 0.45rem; font-size:0.68rem;" data-inspector-action="rerun" data-task-code="' + escapeHtml(currentInspectorTask) + '" data-stage="' + escapeHtml(stage) + '" title="Rollback and rerun from this step">↺</button>');
                }
                const actionsCell = actionButtons.length > 0
                    ? '<div style="display:inline-flex; gap:0.25rem; align-items:center;">' + actionButtons.join('') + '</div>'
                    : '<span style="color:var(--text-dim); font-size:0.7rem;">-</span>';

                const agentFullLabel = formatInspectorAgentLabel(agentProvider, agentModel);
                let agentCellHtml = '<span style="color:var(--text-dim); font-size:0.72rem;">-</span>';
                if (agentProvider) {
                    const modelSub = (agentModel && agentModel.toLowerCase() !== agentProvider.toLowerCase())
                        ? (' <span class="step-agent-model">' + escapeHtml(agentModel) + '</span>')
                        : '';
                    agentCellHtml = '<span class="step-agent-badge" title="' + escapeHtml(agentFullLabel) + '">' + escapeHtml(agentProvider) + modelSub + '</span>';
                }

                return '<tr data-stage="' + escapeHtml(stage) + '">' +
                    '<td style="font-weight:600; white-space:nowrap;"><span style="color:var(--text-dim); font-size:0.7rem; margin-right:0.35rem;">' + (idx + 1) + '.</span>' + escapeHtml(stage) + '</td>' +
                    '<td><span class="step-status-pill" style="' + pillStyle + '">' + statusIcon + ' ' + escapeHtml(rawStatus) + '</span></td>' +
                    '<td style="white-space:nowrap;">' + agentCellHtml + '</td>' +
                    '<td style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-dim); white-space:nowrap;">' + escapeHtml(formatIsoTimestamp(startedRaw)) + '</td>' +
                    '<td style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-dim); white-space:nowrap;">' + escapeHtml(formatIsoTimestamp(finishedRaw)) + '</td>' +
                    '<td class="step-duration-cell" style="font-family:ui-monospace,monospace; font-size:0.72rem; color:var(--text-main); white-space:nowrap;">' + escapeHtml(durationText) + '</td>' +
                    '<td style="white-space:nowrap;">' + detailHtml + '</td>' +
                    '<td style="text-align:right; white-space:nowrap;">' + actionsCell + '</td>' +
                '</tr>';
            }).join('');

            container.innerHTML =
                '<div style="font-size:0.75rem; font-weight:700; text-transform:uppercase; letter-spacing:0.05em; color:var(--text-dim); margin-bottom:0.4rem;">Pipeline Steps (status.log)</div>' +
                '<div class="steps-table-wrap">' +
                    '<table class="steps-table">' +
                        '<thead>' +
                            '<tr>' +
                                '<th>Step</th>' +
                                '<th>Status</th>' +
                                '<th>Agent</th>' +
                                '<th>Started</th>' +
                                '<th>Finished</th>' +
                                '<th>Duration</th>' +
                                '<th>Verdict / Commit</th>' +
                                '<th style="text-align:right;">Actions</th>' +
                            '</tr>' +
                        '</thead>' +
                        '<tbody>' + rowsHtml + '</tbody>' +
                    '</table>' +
                '</div>';
        }

