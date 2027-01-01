        let currentInspectorTask = null;
        let currentInspectorRepoId = null;
        window.activeTaskRepoId = null;

        function taskApiUrl(code, suffix, explicitRepoId) {
            const base = '/api/tasks/' + encodeURIComponent(code) + suffix;
            let rid = (typeof explicitRepoId === 'string' && explicitRepoId.trim()) ? explicitRepoId.trim() : '';
            if (!rid && currentInspectorTask === code && currentInspectorRepoId) {
                rid = currentInspectorRepoId;
            }
            if (!rid && window.activeTaskRepoId) {
                rid = window.activeTaskRepoId;
            }
            if (!rid && Array.isArray(window.lastLoadedTasks)) {
                const match = window.lastLoadedTasks.find(t => String(t.code || '').toUpperCase() === String(code || '').toUpperCase() && t.repo_id);
                if (match && match.repo_id) rid = String(match.repo_id);
            }
            return rid ? (base + '?repo=' + encodeURIComponent(rid)) : base;
        }
        let currentInspectorLogs = [];
        let currentInspectorAnalytics = null;
        let currentInspectorArtifacts = [];
        let currentInspectorChatHistory = [];
        let liveInspectorPhaseUpdates = {};
        let currentInspectorRawOutput = '';
        let currentInspectorPhaseIndex = 0;
        let inspectorSessionId = 0;
        let inspectorRefreshSeq = 0;
        let liveEventSource = null;

        function isCurrentInspectorSession(sessionId, code) {
            return sessionId === inspectorSessionId && currentInspectorTask === code;
        }

        function isCurrentInspectorRefresh(sessionId, refreshSeq, code) {
            return isCurrentInspectorSession(sessionId, code) && refreshSeq === inspectorRefreshSeq;
        }

        function formatAuditTimestamp(ts) {
            if (!ts || typeof ts !== 'string') return '-';
            const trimmed = ts.trim();
            if (!trimmed) return '-';
            return trimmed.replace('T', ' ').replace(/Z$/, ' UTC');
        }

        function renderInspectorErrorBanner(taskObj) {
            const errEl = document.getElementById('inspector-error-banner');
            if (!errEl) return;
            const rawStatus = String((taskObj && taskObj.status) || '').toUpperCase();
            const isErrorState = rawStatus === 'FAILED' || rawStatus === 'TIMED_OUT' || rawStatus === 'VERIFY_FAIL' || rawStatus === 'QUALITY_GATE_FAIL';
            if (!isErrorState) {
                errEl.hidden = true;
                errEl.innerHTML = '';
                return;
            }
            const desc = rawStatus === 'VERIFY_FAIL'
                ? 'Verification gate failed. Inspect verify-results.md or retry the verify stage.'
                : rawStatus === 'QUALITY_GATE_FAIL'
                    ? 'Code review gate failed. Inspect review-report.md or request rework.'
                    : rawStatus === 'TIMED_OUT'
                        ? 'Task execution timed out before completion.'
                        : 'Task execution failed. Review the phase transcript below for details.';
            errEl.hidden = false;
            errEl.innerHTML = '<div class="inspector-error-banner-title"><span class="callout-pill callout-pill-error">ERROR</span><span>' + escapeHtml(rawStatus.replace(/_/g, ' ')) + '</span></div>'
                + '<div class="inspector-question-banner-body">' + escapeHtml(desc) + '</div>';
        }

        function renderInspectorQuestionBanner(code) {
            const bannerEl = document.getElementById('inspector-question-banner');
            if (!bannerEl) return;
            if (!code) {
                renderInspectorErrorBanner(null);
                bannerEl.hidden = true;
                bannerEl.innerHTML = '';
                return;
            }
            const pendingRow = (Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [])
                .find(e => e && e.kind === 'question' && e.status === 'pending');
            const taskObj = (Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [])
                .find(t => String(t.code ?? '') === String(code));
            renderInspectorErrorBanner(taskObj);
            const isWaiting = Boolean(pendingRow) || (taskObj && taskObj.userInput === 'REQUIRED');
            if (!isWaiting) {
                bannerEl.hidden = true;
                bannerEl.innerHTML = '';
                return;
            }
            const questionText = (pendingRow && pendingRow.message)
                || (taskObj && taskObj.pending_question)
                || 'Agent is awaiting your decision or guidance to resume execution.';
            const safeCode = safeTaskCode(code);
            const answerBtn = safeCode
                ? '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:700; padding:0.4rem 0.85rem;" onclick="promptTaskAnswer(\'' + escapeHtml(safeCode) + '\')">💬 Answer &amp; Resume</button>'
                : '';
            bannerEl.hidden = false;
            bannerEl.innerHTML = `
                <div class="inspector-question-banner-title" style="display:flex; align-items:center; gap:0.5rem;"><span class="callout-pill callout-pill-attn">ATTN</span><span>Agent Question Awaiting Your Answer</span></div>
                <div class="inspector-question-banner-body">${escapeHtml(questionText)}</div>
                <div class="inspector-question-banner-actions">
                    ${answerBtn}
                    <span style="font-size:0.75rem; color:var(--text-dim);">Tip: You can promote your answer to <strong>What Would Self Do? (WWSD)</strong> in <code>~/.dusky/wwsd</code>.</span>
                </div>
            `;
        }

        function renderInspectorChatHistoryTable() {
            const container = document.getElementById('inspector-chat-history-container');
            if (!container) return;
            const entries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
            const safeCode = safeTaskCode(currentInspectorTask);
            let bodyHtml = '';
            if (entries.length === 0) {
                bodyHtml = '<div style="padding:0.75rem 0.85rem; font-size:0.78rem; color:var(--text-dim);">No clarification questions or steering commentary recorded yet.</div>';
            } else {
                const rowsHtml = entries.map((entry, idx) => {
                    const kind = String(entry.kind || 'commentary');
                    const phase = String(entry.phase || 'any');
                    const author = String(entry.author || '-');
                    const status = String(entry.status || '');
                    const kindBadge = kind === 'question'
                        ? '<span class="priority-badge" style="background:rgba(245,158,11,0.25); color:#f59e0b; border:1px solid #f59e0b;">Question</span>'
                        : kind === 'qa'
                            ? '<span class="priority-badge" style="background:rgba(14,165,233,0.18); color:#38bdf8; border:1px solid rgba(56,189,248,0.45);">Clarification</span>'
                            : '<span class="priority-badge" style="background:var(--bg-elevated); color:var(--text-dim); border:1px solid var(--border);">Steering</span>';
                    let messageHtml = '';
                    if (entry.question && kind !== 'question') {
                        messageHtml = '<div class="chat-audit-question-line">Q: ' + escapeHtml(entry.question) + '</div>'
                            + '<div class="chat-audit-msg">A: ' + escapeHtml(entry.message || '') + '</div>';
                    } else {
                        messageHtml = '<div class="chat-audit-msg">' + escapeHtml(entry.message || '') + '</div>';
                    }
                    const entryKey = String(entry.id || ('row-' + idx));
                    const isPromoting = promotingWwsdKeys.has(entryKey);
                    let wwsdCell = '';
                    if (kind === 'question' && status === 'pending') {
                        wwsdCell = safeCode
                            ? '<button type="button" class="btn-card-action" style="background:#f59e0b; color:#0f172a; font-weight:600;" data-inspector-action="answer" data-task-code="' + escapeHtml(safeCode) + '">💬 Answer</button>'
                            : '<span style="color:var(--text-dim);">Pending</span>';
                    } else if (entry.promoted_to_wwsd) {
                        wwsdCell = '<span class="wwsd-badge-promoted" title="Saved in ~/.dusky/wwsd (What Would Self Do?)">✓ In WWSD</span>';
                    } else if (entry.message && String(entry.message).trim()) {
                        const disAttr = isPromoting ? ' disabled' : '';
                        const btnLabel = isPromoting ? 'Promoting...' : '★ Promote to WWSD';
                        wwsdCell = '<button type="button" class="btn-card-action btn-wwsd-promote" data-inspector-action="promote-wwsd" data-wwsd-promote-idx="' + idx + '" data-wwsd-entry-id="' + escapeHtml(entryKey) + '"' + disAttr + ' title="Save to ~/.dusky/wwsd (What Would Self Do?)">' + btnLabel + '</button>';
                    } else {
                        wwsdCell = '-';
                    }
                    return '<tr>'
                        + '<td style="white-space:nowrap; color:var(--text-dim);">' + escapeHtml(formatAuditTimestamp(entry.timestamp)) + '</td>'
                        + '<td>' + kindBadge + '<div style="font-size:0.7rem; color:var(--text-dim); margin-top:0.2rem;">' + escapeHtml(phase) + '</div></td>'
                        + '<td style="white-space:nowrap;">' + escapeHtml(author) + '</td>'
                        + '<td>' + messageHtml + '</td>'
                        + '<td style="white-space:nowrap;">' + wwsdCell + '</td>'
                        + '</tr>';
                }).join('');
                bodyHtml = '<table class="chat-audit-table">'
                    + '<thead><tr>'
                    + '<th>Time</th>'
                    + '<th>Type / Phase</th>'
                    + '<th>Author</th>'
                    + '<th>Message / Decision</th>'
                    + '<th title="What Would Self Do? (~/.dusky/wwsd)">WWSD</th>'
                    + '</tr></thead>'
                    + '<tbody>' + rowsHtml + '</tbody>'
                    + '</table>';
            }
            container.innerHTML = '<div class="chat-audit-section">'
                + '<div class="chat-audit-header">'
                + '<span>Chat &amp; Clarification Audit History</span>'
                + '<span style="font-size:0.72rem; font-weight:400; color:var(--text-dim);">Promote standing decisions to <strong>What Would Self Do? (WWSD)</strong></span>'
                + '</div>'
                + bodyHtml
                + '</div>';
        }

        const promotingWwsdKeys = new Set();
        let wwsdPreviewOmitTaskCode = true;

        function closeWwsdPreviewModal() {
            document.getElementById('wwsd-preview-modal')?.classList.remove('open');
        }

        function openWwsdPreviewModal({ taskCode, question, decision, entryKey, generalizableDefault }) {
            if (!decision || !String(decision).trim()) return;
            const codeEl = document.getElementById('wwsd-preview-task-code');
            const keyEl = document.getElementById('wwsd-preview-entry-key');
            if (codeEl) codeEl.value = taskCode || '';
            if (keyEl) keyEl.value = entryKey || '';
            const qEl = document.getElementById('wwsd-preview-question');
            if (qEl) qEl.value = question ? String(question) : '';
            const principleEl = document.getElementById('wwsd-preview-principle');
            const cautionEl = document.getElementById('wwsd-preview-caution');
            if (principleEl) principleEl.value = 'Synthesising…';
            if (cautionEl) { cautionEl.hidden = true; cautionEl.textContent = ''; }
            const scopeGlobal = document.getElementById('wwsd-preview-scope-global');
            const scopeRepo = document.getElementById('wwsd-preview-scope-repo');
            wwsdPreviewOmitTaskCode = true;
            document.getElementById('wwsd-preview-modal')?.classList.add('open');

            duskyFetch('/api/wwsd/synthesize', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    task_code: taskCode || undefined,
                    question: question || undefined,
                    decision: String(decision).trim(),
                }),
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Synthesis failed'); });
                return r.json();
            })
            .then(syn => {
                if (!principleEl) return;
                principleEl.value = (syn && syn.principle) ? syn.principle : String(decision).trim();
                const gen = Boolean(syn && syn.generalizable);
                wwsdPreviewOmitTaskCode = gen;
                if (scopeGlobal && scopeRepo) {
                    scopeGlobal.checked = gen;
                    scopeRepo.checked = !gen;
                }
                if (cautionEl && syn && syn.caution) {
                    cautionEl.textContent = syn.caution;
                    cautionEl.hidden = false;
                }
            })
            .catch(err => {
                if (principleEl) principleEl.value = String(decision).trim();
                wwsdPreviewOmitTaskCode = typeof generalizableDefault === 'boolean' ? generalizableDefault : false;
                showToast('WWSD synthesis fallback: ' + err.message, true);
            });
        }

        function confirmWwsdPreview() {
            const taskCode = document.getElementById('wwsd-preview-task-code')?.value || '';
            const entryKey = document.getElementById('wwsd-preview-entry-key')?.value || '';
            const question = document.getElementById('wwsd-preview-question')?.value || '';
            const principle = document.getElementById('wwsd-preview-principle')?.value?.trim() || '';
            if (!principle) {
                showToast('Principle text is required', true);
                return;
            }
            const scopeRepo = document.getElementById('wwsd-preview-scope-repo')?.checked;
            const scope = scopeRepo ? 'repo' : 'global';
            const omitTaskCode = wwsdPreviewOmitTaskCode || !taskCode;
            if (entryKey) promotingWwsdKeys.add(entryKey);
            renderInspectorChatHistoryTable();
            const sessionId = inspectorSessionId;
            const inspectorCode = currentInspectorTask;

            duskyFetch('/api/wwsd/promote', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    task_code: omitTaskCode ? undefined : taskCode,
                    question: question || undefined,
                    decision: principle,
                    scope: scope,
                    omit_task_code: omitTaskCode,
                }),
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Failed to promote to WWSD'); });
                return r.json();
            })
            .then(res => {
                closeWwsdPreviewModal();
                if (entryKey) promotingWwsdKeys.delete(entryKey);
                if (entryKey && (typeof isCurrentInspectorSession === 'function' ? isCurrentInspectorSession(sessionId, inspectorCode) : (currentInspectorTask === inspectorCode))) {
                    const liveEntries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
                    const liveEntry = liveEntries.find((e, idx) => String(e.id || ('row-' + idx)) === entryKey);
                    if (liveEntry) liveEntry.promoted_to_wwsd = true;
                    renderInspectorChatHistoryTable();
                }
                const where = res && res.path ? res.path : (scope === 'repo' ? 'repo wwsd' : '~/.dusky/wwsd');
                const msg = res && res.already_present
                    ? 'Already recorded in WWSD'
                    : 'Saved reusable principle to ' + where;
                showToast(msg, false);
                if (inspectorCode) refreshInspector();
            })
            .catch(err => {
                if (entryKey) promotingWwsdKeys.delete(entryKey);
                renderInspectorChatHistoryTable();
                showToast('Failed to promote to WWSD: ' + err.message, true);
            });
        }

        function promoteAuditEntryToWwsd(idx) {
            const entries = Array.isArray(currentInspectorChatHistory) ? currentInspectorChatHistory : [];
            let entry = null;
            let entryKey = '';
            if (typeof idx === 'number') {
                entry = entries[idx] || null;
                entryKey = entry ? String(entry.id || ('row-' + idx)) : '';
            } else {
                entryKey = String(idx || '');
                entry = entries.find((e, i) => String(e.id || ('row-' + i)) === entryKey) || null;
            }
            if (!entry || !entry.message || !String(entry.message).trim()) return;
            if (!entryKey || promotingWwsdKeys.has(entryKey)) return;
            openWwsdPreviewModal({
                taskCode: currentInspectorTask || undefined,
                question: entry.question || undefined,
                decision: String(entry.message).trim(),
                entryKey: entryKey,
            });
        }

        let currentInspectorSelectedRunId = null;

        function isPlaceholderAgentProvider(provider) {
            const p = String(provider || '').trim().toLowerCase();
            return !p || p === 'flow' || p === 'orchestrator';
        }

        function formatInspectorAgentLabel(provider, model) {
            if (isPlaceholderAgentProvider(provider)) return '';
            const p = String(provider).trim();
            const m = String(model || '').trim();
            if (m && m.toLowerCase() !== p.toLowerCase() && !m.includes('(')) {
                return p + ' (' + m + ')';
            }
            return p;
        }

        function resetInspectorViewState(code) {
            currentInspectorLogs = [];
            currentInspectorAnalytics = null;
            currentInspectorArtifacts = [];
            currentInspectorChatHistory = [];
            liveInspectorPhaseUpdates = {};
            currentInspectorRawOutput = '';
            currentInspectorPhaseIndex = 0;
            currentInspectorSelectedRunId = null;

            const agentsPill = document.getElementById('inspector-agents-pill');
            if (agentsPill) {
                agentsPill.hidden = true;
                agentsPill.textContent = 'Agent: -';
            }
            const agentHistoryEl = document.getElementById('inspector-agent-history-panel');
            if (agentHistoryEl) {
                agentHistoryEl.hidden = true;
                agentHistoryEl.innerHTML = '';
            }

            const runsEl = document.getElementById('kpi-runs');
            if (runsEl) runsEl.textContent = '0';
            const durEl = document.getElementById('kpi-duration');
            if (durEl) durEl.textContent = '0s';
            const phasesEl = document.getElementById('kpi-phases');
            if (phasesEl) phasesEl.textContent = '0';
            const statusEl = document.getElementById('kpi-status');
            if (statusEl) statusEl.textContent = '-';

            const stepsEl = document.getElementById('inspector-steps-table-container');
            if (stepsEl) stepsEl.innerHTML = '';
            const tabsEl = document.getElementById('inspector-phase-tabs');
            if (tabsEl) tabsEl.innerHTML = '';
            const chatEl = document.getElementById('inspector-chat-history-container');
            if (chatEl) chatEl.innerHTML = '';
            const toggleBtn = document.getElementById('btn-toggle-all-artifacts');
            if (toggleBtn) toggleBtn.style.display = 'none';

            const taskCodeEl = document.getElementById('inspector-task-code');
            const contentEl = document.getElementById('inspector-phase-content');
            const artifactsEl = document.getElementById('inspector-artifacts');
            updateInspectorStartDate(code);
            renderInspectorQuestionBanner(code);
            if (code) {
                if (taskCodeEl) taskCodeEl.textContent = code;
                if (contentEl) {
                    contentEl.innerHTML = '<div class="empty-placeholder">Loading execution logs for ' + escapeHtml(code) + '…</div>';
                }
                if (artifactsEl) artifactsEl.textContent = 'Loading task files…';
            } else {
                if (contentEl) contentEl.innerHTML = '';
                if (artifactsEl) artifactsEl.textContent = '';
            }
        }

        function isTaskCodeInProgress(code) {
            if (!code) return false;
            const norm = String(code).trim().toUpperCase();
            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const t = allTasks.find(item => String(item.code || '').trim().toUpperCase() === norm);
            if (!t) return false;
            const isRunning = !t.paused && Boolean(t.pid);
            const lane = getTaskLane(t, allTasks);
            return isRunning || lane === 'IN_PROGRESS';
        }

        function resolveInspectorTaskObject(code) {
            if (!code) return null;
            const norm = String(code).trim().toUpperCase();
            if (window.inspectorViewDeleted && window.inspectorDeletedTaskMeta
                && String(window.inspectorDeletedTaskMeta.code || '').trim().toUpperCase() === norm) {
                return window.inspectorDeletedTaskMeta;
            }
            const allTasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            return allTasks.find(t => String(t.code || '').trim().toUpperCase() === norm) || null;
        }

        function setInspectorDeletedChrome() {
            const deleted = Boolean(window.inspectorViewDeleted);
            const deletedLabel = document.getElementById('inspector-deleted-label');
            const deleteBtn = document.getElementById('inspector-delete-btn');
            const restoreBtn = document.getElementById('inspector-restore-btn');
            if (deletedLabel) deletedLabel.style.display = deleted ? 'inline' : 'none';
            if (deleteBtn) deleteBtn.style.display = deleted ? 'none' : '';
            if (restoreBtn) restoreBtn.style.display = deleted ? '' : 'none';
        }

        function updateInspectorStartDate(code) {
            const createdEl = document.getElementById('inspector-created-at');
            const startedEl = document.getElementById('inspector-started-at');
            const backlogEl = document.getElementById('inspector-backlog-time');
            const blockedEl = document.getElementById('inspector-blocked-time');
            if (!startedEl) return;
            if (!code) {
                if (createdEl) createdEl.textContent = 'Created: -';
                startedEl.textContent = 'Not started';
                startedEl.title = 'Start button has not been pressed yet';
                if (backlogEl) backlogEl.textContent = 'Backlog: -';
                if (blockedEl) blockedEl.style.display = 'none';
                const wtPanelEmpty = document.getElementById('inspector-worktree-panel');
                if (wtPanelEmpty) wtPanelEmpty.hidden = true;
                setInspectorDeletedChrome();
                return;
            }
            const taskObj = resolveInspectorTaskObject(code);
            setInspectorDeletedChrome();
            const rawCreated = taskObj && typeof taskObj.created_at === 'string' && taskObj.created_at.trim()
                ? taskObj.created_at.trim()
                : (taskObj && typeof taskObj.created === 'string' ? taskObj.created.trim() : '');
            const rawStarted = taskObj && typeof taskObj.started_at === 'string' ? taskObj.started_at.trim() : '';

            if (createdEl) {
                createdEl.textContent = rawCreated ? ('Created: ' + formatIsoTimestamp(rawCreated)) : 'Created: -';
                createdEl.title = rawCreated ? ('Task created at: ' + rawCreated) : 'Task creation timestamp unavailable';
            }
            if (rawStarted) {
                startedEl.textContent = 'Started: ' + formatIsoTimestamp(rawStarted);
                startedEl.title = 'Started (first Start press): ' + rawStarted;
            } else {
                startedEl.textContent = 'Not started';
                startedEl.title = rawCreated
                    ? 'Start button has not been pressed yet (Created: ' + rawCreated + ')'
                    : 'Start button has not been pressed yet';
            }

            if (backlogEl) {
                let backlogMs = (taskObj && typeof taskObj.backlog_duration_ms === 'number') ? taskObj.backlog_duration_ms : null;
                if (backlogMs === null && rawCreated) {
                    const cMs = Date.parse(rawCreated.length === 10 ? (rawCreated + 'T00:00:00Z') : rawCreated);
                    const sMs = rawStarted ? Date.parse(rawStarted) : Date.now();
                    if (!Number.isNaN(cMs) && !Number.isNaN(sMs) && sMs >= cMs) {
                        backlogMs = sMs - cMs;
                    }
                }
                if (backlogMs !== null && backlogMs >= 0) {
                    backlogEl.textContent = 'Backlog: ' + formatDurationMs(backlogMs);
                    backlogEl.title = rawStarted
                        ? 'Neglected in backlog for ' + formatDurationMs(backlogMs) + ' before Start was pressed'
                        : 'Currently neglected in backlog for ' + formatDurationMs(backlogMs);
                } else {
                    backlogEl.textContent = 'Backlog: -';
                }
            }

            if (blockedEl) {
                const blockedMs = (taskObj && typeof taskObj.blocked_duration_ms === 'number') ? taskObj.blocked_duration_ms : 0;
                const isBlockedNow = Boolean(taskObj && taskObj.blocked_since);
                if (blockedMs > 0 || isBlockedNow) {
                    blockedEl.style.display = 'inline-flex';
                    blockedEl.textContent = 'Blocked: ' + formatDurationMs(blockedMs) + (isBlockedNow ? ' (now)' : '');
                    blockedEl.title = isBlockedNow
                        ? 'Currently blocked since ' + taskObj.blocked_since + ' (total: ' + formatDurationMs(blockedMs) + ')'
                        : 'Total cumulative time spent blocked: ' + formatDurationMs(blockedMs);
                } else {
                    blockedEl.style.display = 'none';
                }
            }

            const wtPanel = document.getElementById('inspector-worktree-panel');
            if (wtPanel) {
                const wtName = taskObj && typeof taskObj.worktree_name === 'string' ? taskObj.worktree_name.trim() : '';
                const showWt = Boolean(wtName && wtName !== 'main');
                wtPanel.hidden = !showWt;
                if (showWt) {
                    const branchEl = document.getElementById('inspector-wt-branch');
                    const pathEl = document.getElementById('inspector-wt-path');
                    const integrateEl = document.getElementById('inspector-wt-integrate');
                    const mergedRow = document.getElementById('inspector-wt-merged-row');
                    const mergedEl = document.getElementById('inspector-wt-merged');
                    const branch = taskObj.branch && String(taskObj.branch).trim() ? String(taskObj.branch).trim() : '—';
                    const path = taskObj.worktree_path && String(taskObj.worktree_path).trim() ? String(taskObj.worktree_path).trim() : '—';
                    if (branchEl) branchEl.textContent = branch;
                    if (pathEl) {
                        pathEl.textContent = path;
                        pathEl.title = path;
                    }
                    const integrates = taskObj.merge_on_complete !== false;
                    if (integrateEl) integrateEl.textContent = integrates ? 'On' : 'Off';
                    const mergedAt = taskObj.merged_at && String(taskObj.merged_at).trim() ? String(taskObj.merged_at).trim() : '';
                    if (mergedRow) mergedRow.hidden = !mergedAt;
                    if (mergedEl) mergedEl.textContent = mergedAt ? formatIsoTimestamp(mergedAt) : '—';
                }
            }
        }

        function updateInspectorDeleteButtonState(code) {
            const btn = document.getElementById('inspector-delete-btn');
            if (!btn) return;
            if (window.inspectorViewDeleted) {
                btn.disabled = true;
                btn.style.display = 'none';
                return;
            }
            btn.style.display = '';
            const blocked = isTaskCodeInProgress(code);
            btn.disabled = blocked;
            btn.style.opacity = blocked ? '0.35' : '1';
            btn.style.cursor = blocked ? 'not-allowed' : 'pointer';
            btn.title = blocked ? 'Cannot delete task while in progress' : 'Delete task';
        }

        function toggleInspectorFullscreen() {
            const card = document.getElementById('log-inspector-card');
            const btn = document.getElementById('inspector-fullscreen-btn');
            const icon = document.getElementById('inspector-fullscreen-icon');
            if (!card) return;
            const isFull = card.classList.toggle('fullscreen');
            if (btn) {
                btn.title = isFull ? 'Restore modal width' : 'Expand to full width';
                btn.setAttribute('aria-label', btn.title);
            }
            if (icon) {
                icon.innerHTML = isFull
                    ? '<path d="M4 14h6v6M20 10h-6V4M14 10l7-7M10 14l-7 7"/>'
                    : '<path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/>';
            }
        }

        function handleCardClick(code, e) {
            if (e && e.target && e.target.closest('button, a, input, select, textarea, .agent-picker-wrap, .card-actions')) {
                return;
            }
            openLogInspector(code);
        }

        function openLogInspector(code, repoId, opts) {
            disconnectLiveStream();
            inspectorSessionId += 1;
            inspectorRefreshSeq += 1;
            const sessionId = inspectorSessionId;
            const options = opts && typeof opts === 'object' ? opts : {};
            window.inspectorViewDeleted = Boolean(options.deleted);
            window.inspectorDeletedTaskMeta = options.taskMeta || null;
            currentInspectorTask = code;
            currentInspectorRepoId = (typeof repoId === 'string' && repoId.trim()) ? repoId.trim() : (window.activeTaskRepoId || null);
            resetInspectorViewState(code);
            updateInspectorDeleteButtonState(code);
            updateInspectorStartDate(code);
            document.getElementById('log-inspector-modal').classList.add('open');
            refreshInspector();
            if (!window.inspectorViewDeleted) {
                connectLiveStream(code, sessionId);
            } else {
                const ind = document.getElementById('live-indicator');
                if (ind) ind.style.display = 'none';
            }
        }

        function openDeletedTaskInspector(code) {
            const norm = String(code || '').trim().toUpperCase();
            const items = Array.isArray(window.lastBinTasks) ? window.lastBinTasks : [];
            const taskMeta = items.find(t => String(t.code || '').trim().toUpperCase() === norm) || { code: code };
            closeBinModal();
            openLogInspector(code, null, { deleted: true, taskMeta: taskMeta });
        }

        function restoreTaskFromInspector() {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            restoreTask(code);
            closeLogInspector();
        }

        function closeLogInspector() {
            inspectorSessionId += 1;
            inspectorRefreshSeq += 1;
            disconnectLiveStream();
            document.getElementById('log-inspector-modal').classList.remove('open');
            currentInspectorTask = null;
            currentInspectorRepoId = null;
            window.inspectorViewDeleted = false;
            window.inspectorDeletedTaskMeta = null;
            resetInspectorViewState(null);
            setInspectorDeletedChrome();
        }

        function connectLiveStream(code, sessionId) {
            disconnectLiveStream();
            if (typeof EventSource === 'undefined') return;
            const activeSession = sessionId !== undefined ? sessionId : inspectorSessionId;

            try {
                const sse = new EventSource(taskApiUrl(code, '/stream', currentInspectorRepoId));
                liveEventSource = sse;
                const ind = document.getElementById('live-indicator');

                sse.addEventListener('connected', () => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    if (ind) ind.style.display = 'inline-flex';
                });

                sse.addEventListener('run_active', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.run_id) {
                            if (currentInspectorLogs.length > 0 && currentInspectorLogs[0].run_id !== data.run_id) {
                                currentInspectorLogs = [];
                                renderInspectorTabs();
                            }
                        }
                    } catch (err) {}
                });

                sse.addEventListener('run_transition', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.run_id) {
                            currentInspectorLogs = [];
                            liveInspectorPhaseUpdates = {};
                            currentInspectorPhaseIndex = 0;
                            renderInspectorStepsTable();
                            renderInspectorTabs();
                            const content = document.getElementById('inspector-phase-content');
                            if (content) {
                                content.innerHTML = '<div class="empty-placeholder">New execution run (' + escapeHtml(data.run_id) + ') started…</div>';
                            }
                        }
                    } catch (err) {}
                });

                sse.addEventListener('status', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const data = JSON.parse(e.data);
                        if (data && data.status) {
                            const upperStatus = String(data.status).toUpperCase();
                            const badge = document.getElementById('inspector-status-badge');
                            if (badge) {
                                badge.textContent = upperStatus;
                            }
                            const kpiStatus = document.getElementById('kpi-status');
                            if (kpiStatus) {
                                kpiStatus.textContent = upperStatus;
                            }
                            renderInspectorStepsTable();
                        }
                    } catch (err) {}
                });

                sse.addEventListener('phase_log', e => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    try {
                        const log = JSON.parse(e.data);
                        if (log && log.phase) {
                            if (ind) ind.style.display = 'inline-flex';
                            if (currentInspectorLogs.length > 0 && currentInspectorLogs[0].run_id !== log.run_id) {
                                currentInspectorLogs = [];
                                liveInspectorPhaseUpdates = {};
                                currentInspectorPhaseIndex = 0;
                            }
                            const normPhase = normalizeInspectorStageName(log.phase);
                            if (normPhase) {
                                liveInspectorPhaseUpdates[normPhase] = log;
                            }
                            const existingIdx = currentInspectorLogs.findIndex(l => l.id === log.id || (l.phase === log.phase && l.run_id === log.run_id));
                            if (existingIdx >= 0) {
                                currentInspectorLogs[existingIdx] = log;
                            } else {
                                currentInspectorLogs.push(log);
                            }
                            const phasesEl = document.getElementById('kpi-phases');
                            if (phasesEl) {
                                const prevCount = parseInt(phasesEl.textContent, 10) || 0;
                                if (currentInspectorLogs.length > prevCount) {
                                    phasesEl.textContent = String(currentInspectorLogs.length);
                                }
                            }
                            renderInspectorStepsTable();
                            renderInspectorTabs();
                            selectInspectorPhase(currentInspectorPhaseIndex);
                        }
                    } catch (err) {}
                });

                sse.onerror = () => {
                    if (!isCurrentInspectorSession(activeSession, code) || liveEventSource !== sse) return;
                    if (ind) ind.style.display = 'none';
                };
            } catch (err) {}
        }

        function disconnectLiveStream() {
            if (liveEventSource) {
                liveEventSource.close();
                liveEventSource = null;
            }
            const ind = document.getElementById('live-indicator');
            if (ind) ind.style.display = 'none';
        }

