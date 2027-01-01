        function refreshInspector() {
            if (!currentInspectorTask) return;
            const code = currentInspectorTask;
            const sessionId = inspectorSessionId;
            inspectorRefreshSeq += 1;
            const refreshSeq = inspectorRefreshSeq;
            updateInspectorDeleteButtonState(code);
            updateInspectorStartDate(code);

            duskyFetch(taskApiUrl(code, '/artifacts'))
                .then(r => {
                    if (!r.ok) {
                        return r.json().then(b => {
                            throw new Error(b.error || 'Unable to load task files');
                        }).catch(e => {
                            throw (e instanceof Error ? e : new Error('Unable to load task files'));
                        });
                    }
                    return r.json();
                })
                .then(files => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorArtifacts = Array.isArray(files) ? files : [];
                    liveInspectorPhaseUpdates = {};
                    renderInspectorStepsTable();
                    renderInspectorTabs();
                    const tabsNow = getInspectorPhaseEntries();
                    const activeTab = tabsNow[currentInspectorPhaseIndex];
                    const hasRealReqLog = Array.isArray(currentInspectorLogs)
                        && currentInspectorLogs.some(l => normalizeInspectorStageName(l && l.phase) === 'requirement');
                    const isSynthesizedReqActive = Boolean(
                        activeTab
                        && normalizeInspectorStageName(activeTab.phase) === 'requirement'
                        && !hasRealReqLog
                    );
                    if (
                        tabsNow.length > 0
                        && (isSynthesizedReqActive || (!document.getElementById('active-phase-preview') && !document.getElementById('active-terminal-text')))
                    ) {
                        selectInspectorPhase(Math.min(currentInspectorPhaseIndex, tabsNow.length - 1));
                    }
                    renderInspectorArtifactsList();
                })
                .catch(err => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorArtifacts = [];
                    renderInspectorArtifactsList();
                    const artifactsEl = document.getElementById('inspector-artifacts');
                    if (artifactsEl) artifactsEl.textContent = err.message;
                });

            duskyFetch(taskApiUrl(code, '/analytics'))
                .then(r => r.ok ? r.json() : null)
                .then(analytics => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    if (analytics) {
                        currentInspectorAnalytics = analytics;
                        const runsEl = document.getElementById('kpi-runs');
                        if (runsEl) runsEl.textContent = analytics.total_runs || 0;
                        const durEl = document.getElementById('kpi-duration');
                        if (durEl) durEl.textContent = formatDurationMs(analytics.total_duration_ms);
                        const phasesEl = document.getElementById('kpi-phases');
                        if (phasesEl) phasesEl.textContent = (analytics.phase_timings || []).length;
                        const statusEl = document.getElementById('kpi-status');
                        if (statusEl) statusEl.textContent = (analytics.latest_status || '-').toUpperCase();
                        renderInspectorStepsTable();
                    }
                })
                .catch(() => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                });

            duskyFetch(taskApiUrl(code, '/logs'))
                .then(r => {
                    if (!r.ok) {
                        return r.json().then(b => {
                            throw new Error(b.error || 'Unable to load execution logs');
                        }).catch(e => {
                            throw (e instanceof Error ? e : new Error('Unable to load execution logs'));
                        });
                    }
                    return r.json();
                })
                .then(logs => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorLogs = Array.isArray(logs) ? logs : [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorStepsTable();
                    renderInspectorTabs();
                    const entries = getInspectorPhaseEntries();
                    if (entries.length > 0) {
                        selectInspectorPhase(0);
                    } else {
                        const contentEl = document.getElementById('inspector-phase-content');
                        if (contentEl) {
                            contentEl.innerHTML =
                                '<div class="empty-placeholder">No execution logs recorded yet for ' + escapeHtml(code) + '</div>';
                        }
                    }
                })
                .catch(err => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorLogs = [];
                    currentInspectorPhaseIndex = 0;
                    renderInspectorTabs();
                    const contentEl = document.getElementById('inspector-phase-content');
                    if (contentEl) {
                        contentEl.innerHTML =
                            '<div class="empty-placeholder">Failed to load logs: ' + escapeHtml(err.message) + '</div>';
                    }
                });

            duskyFetch(taskApiUrl(code, '/chat-history'))
                .then(r => r.ok ? r.json() : [])
                .then(entries => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorChatHistory = Array.isArray(entries) ? entries : [];
                    renderInspectorQuestionBanner(code);
                    renderInspectorChatHistoryTable();
                })
                .catch(() => {
                    if (!isCurrentInspectorRefresh(sessionId, refreshSeq, code)) return;
                    currentInspectorChatHistory = [];
                    renderInspectorQuestionBanner(code);
                });
        }

        function getInspectorPhaseEntries() {
            const rawLogs = Array.isArray(currentInspectorLogs) ? currentInspectorLogs.slice() : [];
            const hasRequirementLog = rawLogs.some(l => normalizeInspectorStageName(l && l.phase) === 'requirement');
            if (!hasRequirementLog) {
                const files = Array.isArray(currentInspectorArtifacts) ? currentInspectorArtifacts : [];
                const reqFile = files.find(f => {
                    const p = (f && f.path ? f.path : '').toLowerCase();
                    return p === 'requirement-spec.md' || p.endsWith('/requirement-spec.md');
                });
                const { rows } = computeInspectorStepRows();
                const reqRow = rows.find(r => r.stage === 'requirement');
                const hasLaterLogs = rawLogs.length > 0;
                if (reqFile || (reqRow && reqRow.rawStatus !== 'pending') || hasLaterLogs) {
                    const synthesized = {
                        phase: 'requirement',
                        status: (reqRow && reqRow.rawStatus) || (hasLaterLogs ? 'complete' : 'pending'),
                        verdict: (reqRow && reqRow.verdictVal) || (hasLaterLogs ? 'PASS' : ''),
                        started_at: (reqRow && reqRow.startedRaw) || null,
                        completed_at: (reqRow && reqRow.finishedRaw) || null,
                        duration_ms: null,
                        log_output: reqFile && typeof reqFile.content === 'string'
                            ? reqFile.content
                            : 'Requirement phase completed (no raw execution transcript recorded in the latest run).',
                    };
                    rawLogs.unshift(synthesized);
                }
            }
            const order = ['requirement', 'research', 'design', 'implement', 'verify', 'review', 'observation', 'git-commit'];
            return rawLogs.sort((a, b) => {
                const ia = order.indexOf(normalizeInspectorStageName(a && a.phase));
                const ib = order.indexOf(normalizeInspectorStageName(b && b.phase));
                return (ia === -1 ? 99 : ia) - (ib === -1 ? 99 : ib);
            });
        }

        function renderInspectorTabs() {
            const tabsContainer = document.getElementById('inspector-phase-tabs');
            const entries = getInspectorPhaseEntries();
            if (entries.length === 0) {
                tabsContainer.innerHTML = '';
                return;
            }

            tabsContainer.innerHTML = entries.map((log, idx) => {
                const verdict = (log.verdict || '').toUpperCase();
                let icon = '⚡';
                if (verdict === 'PASS' || normalizeStepStatus(log.status, log) === 'complete') icon = '✓';
                else if (verdict === 'FAIL') icon = '✕';
                const activeClass = (idx === currentInspectorPhaseIndex) ? ' active' : '';
                return `<button class="phase-tab${activeClass}" onclick="selectInspectorPhase(${idx})">
                    ${icon} ${escapeHtml(log.phase)}
                </button>`;
            }).join('');
        }

        function setInspectorPhaseViewMode(mode) {
            const isPreview = mode === 'preview';
            const previewEl = document.getElementById('active-phase-preview');
            const sourceEl = document.getElementById('active-terminal-text');
            const btnPreview = document.getElementById('phase-view-preview-btn');
            const btnSource = document.getElementById('phase-view-source-btn');
            if (previewEl) previewEl.hidden = !isPreview;
            if (sourceEl) sourceEl.hidden = isPreview;
            if (btnPreview) {
                btnPreview.setAttribute?.('aria-pressed', isPreview ? 'true' : 'false');
                btnPreview.style.background = isPreview ? 'var(--accent)' : '';
                btnPreview.style.color = isPreview ? 'var(--bg-base)' : '';
            }
            if (btnSource) {
                btnSource.setAttribute?.('aria-pressed', isPreview ? 'false' : 'true');
                btnSource.style.background = !isPreview ? 'var(--accent)' : '';
                btnSource.style.color = !isPreview ? 'var(--bg-base)' : '';
            }
        }

        function selectInspectorPhase(idx) {
            const entries = getInspectorPhaseEntries();
            currentInspectorPhaseIndex = idx;
            renderInspectorTabs();
            const log = entries[idx];
            if (!log) return;

            const verdict = (log.verdict || 'NONE').toUpperCase();
            const dur = formatDurationMs(log.duration_ms);
            const rawOutput = (log.log_output === null || log.log_output === undefined) ? 'No output recorded for this phase.' : (log.log_output === '' ? '(phase produced no output)' : log.log_output);
            currentInspectorRawOutput = rawOutput;

            const normPhase = normalizeInspectorStageName(log.phase);
            const { rows, lastNonPendingIdx } = computeInspectorStepRows();
            const stageRow = rows.find(r => r.stage === normPhase);
            const headerPolicy = getStageActionPolicy(stageRow, lastNonPendingIdx);
            const isCompletedPhase = normalizeStepStatus(log.status, log) === 'complete'
                || (stageRow && stageRow.rawStatus === 'complete');
            const defaultMode = isCompletedPhase ? 'preview' : 'source';
            const safeTask = escapeHtml(currentInspectorTask);
            const safePhase = escapeHtml(log.phase);
            let phaseActionBtns = '';
            if (headerPolicy.canPass) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#10b981;" data-inspector-action="verdict" data-task-code="${safeTask}" data-stage="${safePhase}" data-verdict="pass" title="Approve stage gate">✓ Pass</button>`;
            }
            if (headerPolicy.canFail) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#ef4444;" data-inspector-action="verdict" data-task-code="${safeTask}" data-stage="${safePhase}" data-verdict="fail" title="Reject stage gate">✕ Fail</button>`;
            }
            if (headerPolicy.canRerun) {
                phaseActionBtns += `<button type="button" class="btn-card-action btn-secondary" style="color:#f59e0b;" data-inspector-action="rerun" data-task-code="${safeTask}" data-stage="${safePhase}" title="Rollback and rerun from this stage">↺ Rerun</button>`;
            }

            const phaseAgentLabel = formatInspectorAgentLabel(
                log.provider || (stageRow && stageRow.agentProvider) || '',
                log.model || (stageRow && stageRow.agentModel) || ''
            );
            const phaseAgentBadgeHtml = phaseAgentLabel
                ? `<span class="step-agent-badge" title="Executed by ${escapeHtml(phaseAgentLabel)}">${escapeHtml(phaseAgentLabel)}</span>`
                : '';

            const container = document.getElementById('inspector-phase-content');
            container.innerHTML = `
                <div style="display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:0.5rem; margin-bottom:0.75rem;">
                    <div>
                        <strong style="font-size:1rem; color:var(--text-main);">${escapeHtml(log.phase.toUpperCase())}</strong>
                        <span style="font-size:0.75rem; color:var(--text-dim); margin-left:0.5rem;" title="${escapeHtml(log.started_at || '')}">Started: ${escapeHtml(formatIsoTimestamp(log.started_at))}</span>
                    </div>
                    <div style="display:flex; gap:0.4rem; align-items:center; flex-wrap:wrap;">
                        ${phaseAgentBadgeHtml}
                        <span class="priority-badge" style="background:var(--bg-elevated); color:var(--text-dim);">${escapeHtml(dur)}</span>
                        <span class="priority-badge" style="background:${verdict === 'PASS' ? 'rgba(16,185,129,0.2)' : (verdict === 'FAIL' ? 'rgba(239,68,68,0.2)' : 'rgba(148,163,184,0.2)')}; color:${verdict === 'PASS' ? '#10b981' : (verdict === 'FAIL' ? '#ef4444' : '#94a3b8')};">
                            ${escapeHtml(verdict)}
                        </span>
                        <button type="button" id="phase-view-preview-btn" class="btn-card-action btn-secondary icon-action-btn" onclick="setInspectorPhaseViewMode('preview')" aria-pressed="${defaultMode === 'preview' ? 'true' : 'false'}" title="Preview rendered Markdown" aria-label="Preview"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg></button>
                        <button type="button" id="phase-view-source-btn" class="btn-card-action btn-secondary icon-action-btn" onclick="setInspectorPhaseViewMode('source')" aria-pressed="${defaultMode === 'source' ? 'true' : 'false'}" title="View raw source output" aria-label="Source"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg></button>
                        ${phaseActionBtns}
                        <button type="button" class="btn-card-action btn-secondary icon-action-btn" onclick="copyTerminalOutput()" title="Copy phase output" aria-label="Copy"><svg class="ui-icon" style="width:14px;height:14px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg></button>
                    </div>
                </div>
                <div id="active-phase-preview" class="phase-markdown-preview markdown-body"${defaultMode === 'preview' ? '' : ' hidden'}></div>
                <pre class="terminal-block" id="active-terminal-text"${defaultMode === 'source' ? '' : ' hidden'}>${escapeHtml(rawOutput)}</pre>
            `;
            const previewEl = document.getElementById('active-phase-preview');
            if (previewEl) {
                renderMarkdown(previewEl, rawOutput);
            }
            setInspectorPhaseViewMode(defaultMode);
        }

        function updateVerdictActionHint() {
            const actionSelect = document.getElementById('verdict-action');
            const hintEl = document.getElementById('verdict-action-hint');
            const autoStartWrap = document.getElementById('verdict-autostart-wrap');
            if (!actionSelect || !hintEl) return;
            const val = actionSelect.value;
            const hints = {
                'promote': 'Marks review and git-commit complete in status.log and promotes the task card directly to the Completed column.',
                'advance_and_run': 'Marks this stage complete, advances the task milestone, and immediately resumes pipeline execution for the next stage.',
                'pass_only': 'Marks this stage complete and updates the task milestone without spawning a background runner.',
                'rollback_implement': 'Resets implement, verify, review, and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked (or restarts rework immediately).',
                'rollback_verify': 'Resets verify, review, and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked.',
                'rollback_review': 'Resets review and git-commit to pending, saves your notes as top-priority instructions, and moves the task to Blocked.',
                'fail_gate': 'Marks this stage gate as failed, resets any subsequent stages to pending, and moves the task card to the Blocked column.'
            };
            hintEl.textContent = hints[val] || '';
            if (autoStartWrap) {
                if (val.startsWith('rollback_') || val === 'fail_gate') {
                    autoStartWrap.style.display = 'flex';
                } else {
                    autoStartWrap.style.display = 'none';
                }
            }
        }

        function overrideVerdict(code, phase, verdict) {
            const normVerdict = (verdict || 'pass').toLowerCase();
            const normPhase = (phase || 'review').toLowerCase();
            const isPass = normVerdict === 'pass';
            document.getElementById('verdict-task-code').value = code;
            document.getElementById('verdict-phase').value = normPhase;
            document.getElementById('verdict-value').value = normVerdict;
            document.getElementById('verdict-display-task').textContent = code;
            document.getElementById('verdict-display-phase').textContent = normPhase;

            const badge = document.getElementById('verdict-modal-badge');
            const titleEl = document.getElementById('verdict-modal-title');
            const submitBtn = document.getElementById('verdict-submit-btn');
            const actionSelect = document.getElementById('verdict-action');
            const reasonLabel = document.getElementById('verdict-reason-label');
            const reasonInput = document.getElementById('verdict-reason');
            const autoStartCheck = document.getElementById('verdict-auto-start');
            if (autoStartCheck) autoStartCheck.checked = false;

            if (isPass) {
                badge.textContent = '✓ PASS';
                badge.style.background = 'rgba(16, 185, 129, 0.2)';
                badge.style.color = '#10b981';
                badge.style.border = '1px solid rgba(16, 185, 129, 0.45)';
                titleEl.textContent = normPhase === 'review' ? 'Approve Review & Promote' : 'Approve Stage Gate';
                submitBtn.textContent = normPhase === 'review' ? 'Approve & Promote' : 'Confirm Pass';
                submitBtn.style.background = '#10b981';
                submitBtn.style.borderColor = '#10b981';
                submitBtn.style.color = '#ffffff';
                if (reasonLabel) reasonLabel.textContent = 'Approval Notes (Optional)';
                reasonInput.value = 'Approved by operator';
                if (normPhase === 'review' || normPhase === 'git-commit' || normPhase === 'commit') {
                    actionSelect.innerHTML =
                        '<option value="promote">Promote to Completed (Complete Review &amp; Commit)</option>' +
                        '<option value="advance_and_run">Approve Review &amp; Run Commit Stage Now</option>' +
                        '<option value="pass_only">Mark Review Passed Only (Keep in Review)</option>';
                } else {
                    actionSelect.innerHTML =
                        '<option value="advance_and_run">Approve Gate &amp; Proceed to Next Phase</option>' +
                        '<option value="pass_only">Mark Gate Passed Only (Keep Paused)</option>' +
                        '<option value="promote">Promote Task Directly to Completed</option>';
                }
            } else {
                badge.textContent = '✕ FAIL';
                badge.style.background = 'rgba(239, 68, 68, 0.2)';
                badge.style.color = '#ef4444';
                badge.style.border = '1px solid rgba(239, 68, 68, 0.45)';
                titleEl.textContent = 'Reject Gate & Request Rework';
                submitBtn.textContent = 'Reject & Apply';
                submitBtn.style.background = '#ef4444';
                submitBtn.style.borderColor = '#ef4444';
                submitBtn.style.color = '#ffffff';
                if (reasonLabel) reasonLabel.textContent = 'Rework Instructions / Rejection Reason';
                reasonInput.value = 'Requires implementation rework';
                actionSelect.innerHTML =
                    '<option value="rollback_implement">Rollback to Implement &amp; Request Rework (Blocked)</option>' +
                    '<option value="rollback_verify">Rollback to Verify &amp; Request Re-verification</option>' +
                    '<option value="rollback_review">Rollback to Review &amp; Re-evaluate</option>' +
                    '<option value="fail_gate">Mark Current Stage Gate as Failed (Blocked)</option>';
            }

            updateVerdictActionHint();
            document.getElementById('verdict-modal').classList.add('open');
            setTimeout(() => {
                reasonInput.focus();
                reasonInput.select();
            }, 50);
        }

        function closeVerdictModal() {
            document.getElementById('verdict-modal').classList.remove('open');
        }

        function handleConfirmVerdict(e) {
            e.preventDefault();
            const code = document.getElementById('verdict-task-code').value;
            const phase = document.getElementById('verdict-phase').value;
            const verdict = document.getElementById('verdict-value').value;
            const reason = document.getElementById('verdict-reason').value;
            const action = document.getElementById('verdict-action').value;
            const autoStart = Boolean(document.getElementById('verdict-auto-start') && document.getElementById('verdict-auto-start').checked);
            closeVerdictModal();

            let rollbackTo = null;
            if (action === 'rollback_implement') rollbackTo = 'implement';
            else if (action === 'rollback_verify') rollbackTo = 'verify';
            else if (action === 'rollback_review') rollbackTo = 'review';

            duskyFetch(taskApiUrl(code, '/verdict'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    phase: phase,
                    verdict: verdict,
                    reason: reason.trim() || null,
                    reviewer: 'operator',
                    action: action,
                    rollback_to: rollbackTo
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                if (verdict === 'pass' && action === 'advance_and_run') {
                    showToast('Gate ' + phase.toUpperCase() + ' approved for ' + code + '. Proceeding to next phase...', false);
                    startTask(code);
                } else if (verdict === 'fail' && autoStart) {
                    showToast('Gate ' + phase.toUpperCase() + ' rejected for ' + code + '. Starting rework...', false);
                    startTask(code);
                } else {
                    showToast(res.message || ('Verdict ' + verdict.toUpperCase() + ' applied for ' + code), false);
                    refreshBoard();
                }
                if (currentInspectorTask === code) refreshInspector();
            })
            .catch(err => {
                showToast('Failed to record verdict: ' + err.message, true);
            });
        }

        function rerunStage(code, phase) {
            const normPhase = (phase || 'implement').toLowerCase();
            document.getElementById('rerun-task-code').value = code;
            document.getElementById('rerun-phase').value = normPhase;
            document.getElementById('rerun-display-task').textContent = code;
            document.getElementById('rerun-display-phase').textContent = normPhase;
            const reasonInput = document.getElementById('rerun-reason');
            reasonInput.value = 'Iterative refinement';
            const autoStartCheck = document.getElementById('rerun-auto-start');
            if (autoStartCheck) autoStartCheck.checked = true;
            document.getElementById('rerun-modal').classList.add('open');
            setTimeout(() => {
                reasonInput.focus();
                reasonInput.select();
            }, 50);
        }

        function closeRerunModal() {
            document.getElementById('rerun-modal').classList.remove('open');
        }

        function handleConfirmRerun(e) {
            e.preventDefault();
            const code = document.getElementById('rerun-task-code').value;
            const phase = document.getElementById('rerun-phase').value;
            const reason = document.getElementById('rerun-reason').value;
            const autoStart = Boolean(document.getElementById('rerun-auto-start') && document.getElementById('rerun-auto-start').checked);
            closeRerunModal();

            duskyFetch(taskApiUrl(code, '/rerun'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    phase: phase,
                    reason: reason ? reason.trim() : null,
                    operator: 'operator'
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                if (autoStart) {
                    showToast('Rolled back ' + code + ' to ' + phase.toUpperCase() + '. Starting execution...', false);
                    startTask(code);
                } else {
                    showToast('Stage ' + phase.toUpperCase() + ' rollback applied for ' + code, false);
                    refreshBoard();
                }
                if (currentInspectorTask === code) refreshInspector();
            })
            .catch(err => {
                showToast('Failed to rollback stage: ' + err.message, true);
            });
        }

        function promptTaskAnswer(code, repoId) {
            if (typeof repoId === 'string' && repoId.trim()) window.activeTaskRepoId = repoId.trim();
            duskyFetch(taskApiUrl(code, '/input'))
                .then(r => {
                    if (!r.ok) throw new Error('Failed to query task input status');
                    return r.json();
                })
                .then(info => {
                    const question = info.question || 'Agent is awaiting human decision or guidance.';
                    document.getElementById('answer-task-code').value = code;
                    const qidElem = document.getElementById('answer-question-id');
                    if (qidElem) qidElem.value = info.question_id || '';
                    document.getElementById('answer-display-task').textContent = code;
                    document.getElementById('answer-question-text').textContent = question;
                    const ansInput = document.getElementById('answer-input-text');
                    ansInput.value = '';
                    const promoteBox = document.getElementById('answer-promote-wwsd');
                    if (promoteBox) promoteBox.checked = false;
                    document.getElementById('answer-modal').classList.add('open');
                    setTimeout(() => ansInput.focus(), 50);
                })
                .catch(err => {
                    showToast('Error: ' + err.message, true);
                });
        }

        function closeAnswerModal() {
            const promoteBox = document.getElementById('answer-promote-wwsd');
            if (promoteBox) promoteBox.checked = false;
            document.getElementById('answer-modal').classList.remove('open');
        }

        function handleConfirmAnswer(e) {
            e.preventDefault();
            const code = document.getElementById('answer-task-code').value;
            const qidElem = document.getElementById('answer-question-id');
            const questionId = qidElem ? qidElem.value : null;
            const answer = document.getElementById('answer-input-text').value;
            const promoteBox = document.getElementById('answer-promote-wwsd');
            const promoteToWwsd = Boolean(promoteBox && promoteBox.checked);
            const questionText = document.getElementById('answer-question-text')?.textContent || '';
            if (!answer || !answer.trim()) return;
            closeAnswerModal();

            duskyFetch(taskApiUrl(code, '/input'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({
                    answer: answer.trim(),
                    question_id: questionId || undefined,
                    operator: 'operator',
                    promote_to_wwsd: false
                })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Answer delivered for ' + code + '. Pipeline resuming.', false);
                refreshBoard();
                if (currentInspectorTask === code) refreshInspector();
                if (promoteToWwsd) {
                    openWwsdPreviewModal({
                        taskCode: code,
                        question: questionText.trim() || undefined,
                        decision: answer.trim(),
                        entryKey: '',
                    });
                }
            })
            .catch(err => {
                showToast('Failed to deliver answer: ' + err.message, true);
            });
        }

        function escapeHtml(str) {
            if (str === null || str === undefined) return '';
            return String(str)
                .replace(/&/g, '&amp;')
                .replace(/</g, '&lt;')
                .replace(/>/g, '&gt;')
                .replace(/"/g, '&quot;')
                .replace(/'/g, '&#39;');
        }

        function safeTaskCode(code) {
            const norm = String(code ?? '').trim();
            return /^[A-Za-z0-9_-]+$/.test(norm) ? norm : null;
        }

        function resolveTaskStartStageTimestamps(taskObj, rawStatus) {
            const taskStartedAt = taskObj && taskObj.started_at ? taskObj.started_at : null;
            if (!taskStartedAt) {
                return { startedRaw: null, finishedRaw: null };
            }
            return {
                startedRaw: taskStartedAt,
                finishedRaw: rawStatus !== 'running' ? taskStartedAt : null,
            };
        }

        function buildCardActionBindings(safeCode, escapedCodeAttr, rawRepoId) {
            const trimmedRepoId = typeof rawRepoId === 'string' ? rawRepoId.trim() : '';
            const safeRepoArg = trimmedRepoId
                ? (', \'' + trimmedRepoId.replace(/[^A-Za-z0-9_-]/g, '') + '\'')
                : '';
            return {
                bindStartAction: safeCode
                    ? 'onclick="startTask(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="start" data-task-code="' + escapedCodeAttr + '"',
                bindAnswerAction: safeCode
                    ? 'onclick="promptTaskAnswer(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="answer" data-task-code="' + escapedCodeAttr + '"',
                bindInspectAction: safeCode
                    ? 'onclick="openLogInspector(\'' + safeCode + '\'' + safeRepoArg + ')"'
                    : 'data-card-action="inspect" data-task-code="' + escapedCodeAttr + '"',
                bindPauseGracefulAction: safeCode
                    ? 'onclick="pauseTask(\'' + safeCode + '\', \'graceful\'' + safeRepoArg + ')"'
                    : 'data-card-action="pause-graceful" data-task-code="' + escapedCodeAttr + '"',
            };
        }

        function restoreCardFocusIfLostToBody(cardId, controlId, board) {
            if (!cardId || document.activeElement !== document.body) return;
            const card = document.getElementById(cardId);
            const controls = card
                ? Array.from(card.querySelectorAll('[data-card-control]:not(:disabled)'))
                    .filter(control => control.getClientRects().length > 0)
                : [];
            const target = controls.find(control => control.dataset.cardControl === controlId)
                || controls.find(control => control.dataset.cardControl === 'inspect')
                || controls[0]
                || board;
            target.focus({ preventScroll: true });
        }

        function resolveTaskDisplayTitle(code, fallbackTitle) {
            const tasks = Array.isArray(window.lastLoadedTasks) ? window.lastLoadedTasks : [];
            const found = tasks.find(t => String(t.code ?? '') === String(code ?? ''));
            if (found) {
                return String(found.title || found.slug || found.code || '');
            }
            return String(fallbackTitle || code || '');
        }

        function handleBoardDelegatedClick(e) {
            const target = e && e.target;
            if (!target || typeof target.closest !== 'function') return;

            const providerBtn = target.closest('[data-card-action="set-provider"]');
            if (providerBtn) {
                setTaskCli(
                    providerBtn.getAttribute('data-task-code') || '',
                    providerBtn.getAttribute('data-provider-id') || '',
                    e
                );
                return;
            }

            const pickerBtn = target.closest('[data-card-action="toggle-agent-menu"]');
            if (pickerBtn) {
                toggleAgentMenu(pickerBtn.getAttribute('data-task-code') || '', e);
                return;
            }

            if (target.closest('.agent-picker-menu')) {
                e.stopPropagation();
                return;
            }

            const depPill = target.closest('[data-card-action="scroll-dependency"]');
            if (depPill) {
                scrollToTask(depPill.getAttribute('data-dep-code') || '', e);
                return;
            }

            const clickedCard = target.closest('.task-card');
            window.activeTaskRepoId = clickedCard ? (clickedCard.getAttribute('data-repo-id') || null) : null;
            const actionBtn = target.closest('[data-card-action]');
            if (actionBtn) {
                const code = actionBtn.getAttribute('data-task-code') || '';
                const action = actionBtn.getAttribute('data-card-action');
                if (action === 'delete') {
                    const title = resolveTaskDisplayTitle(code, actionBtn.getAttribute('data-task-title'));
                    openDeleteTaskModal(code, title);
                } else if (action === 'cancel-queue') {
                    pauseTask(code, 'immediate');
                } else if (action === 'retry') {
                    retryTask(code, actionBtn.getAttribute('data-gate') || 'verify', window.activeTaskRepoId);
                } else if (action === 'override-verdict') {
                    overrideVerdict(
                        code,
                        actionBtn.getAttribute('data-gate') || 'verify',
                        actionBtn.getAttribute('data-verdict') || 'pass'
                    );
                } else if (action === 'pause-graceful') {
                    pauseTask(code, 'graceful');
                } else if (action === 'pause-immediate') {
                    pauseTask(code, 'immediate');
                } else if (action === 'start') {
                    startTask(code);
                } else if (action === 'archive') {
                    toggleTaskArchive(code, true);
                } else if (action === 'unarchive') {
                    toggleTaskArchive(code, false);
                } else if (action === 'commentary') {
                    const cardRepo = clickedCard ? clickedCard.getAttribute('data-repo-id') : null;
                    openCommentaryModal(code, cardRepo);
                } else if (action === 'inspect') {
                    openLogInspector(code);
                } else if (action === 'finops') {
                    if (e && typeof e.stopPropagation === 'function') e.stopPropagation();
                    openFinOpsModal(code);
                } else if (action === 'answer') {
                    promptTaskAnswer(code);
                }
                return;
            }

            const card = target.closest('.task-card[data-task-code]');
            if (card) {
                handleCardClick(card.getAttribute('data-task-code') || '', e);
            }
        }

        const taskBoardElement = document.getElementById('task-board');
        if (taskBoardElement && typeof taskBoardElement.addEventListener === 'function') {
            taskBoardElement.addEventListener('click', handleBoardDelegatedClick);
        }
        const attentionTrackEl = document.getElementById('attention-drawer-track');
        if (attentionTrackEl && typeof attentionTrackEl.addEventListener === 'function') {
            attentionTrackEl.addEventListener('click', handleBoardDelegatedClick);
        }

        function copyTerminalOutput() {
            const el = document.getElementById('active-terminal-text');
            const text = currentInspectorRawOutput || (el ? el.textContent : '');
            if (!text && !el) return;
            navigator.clipboard.writeText(text)
                .then(() => showToast('Log copied to clipboard', false))
                .catch(() => showToast('Failed to copy', true));
        }

        window.availableProviders = [];
        window.currentDefaultProvider = 'gemini';
        window.openAgentMenuTaskCode = null;

        function toggleAgentMenu(code, e) {
            if (e) e.stopPropagation();
            const norm = (code || '').toUpperCase().trim();
            if (window.openAgentMenuTaskCode === norm) {
                window.openAgentMenuTaskCode = null;
            } else {
                window.openAgentMenuTaskCode = norm;
            }
            document.querySelectorAll('.agent-picker-menu').forEach(menu => {
                if (menu.getAttribute('data-task') === window.openAgentMenuTaskCode) {
                    menu.classList.add('open');
                } else {
                    menu.classList.remove('open');
                }
            });
        }

        document.addEventListener('click', () => {
            if (window.openAgentMenuTaskCode) {
                window.openAgentMenuTaskCode = null;
                document.querySelectorAll('.agent-picker-menu.open').forEach(menu => {
                    menu.classList.remove('open');
                });
            }
        });

        function isDepSatisfied(depCode, allTasks, parentTask) {
            const norm = (depCode || '').trim().toUpperCase();
            if (!norm) return true;
            if (parentTask && typeof parentTask.queued === 'boolean') {
                const unresolved = Array.isArray(parentTask.unresolved_prerequisites)
                    ? parentTask.unresolved_prerequisites
                    : [];
                return !unresolved.some(u => String(u || '').trim().toUpperCase() === norm);
            }
            const found = allTasks.find(t => (t.code || '').toUpperCase() === norm);
            if (!found) return false;
            if (found.archived) return true;
            const st = (found.stage || found.status || '').toUpperCase().trim();
            const raw = (found.status || '').toUpperCase().trim();
            return ['TASK_COMPLETED', 'COMPLETED', 'CLOSED', 'REVIEW_DONE', 'OBSERVATION_DONE'].includes(st)
                || ['TASK_COMPLETED', 'COMPLETED', 'CLOSED', 'REVIEW_DONE', 'OBSERVATION_DONE'].includes(raw);
        }

        function getTaskUnresolvedDeps(task, allTasks) {
            if (!task) return [];
            if (typeof task.queued === 'boolean') {
                return Array.isArray(task.unresolved_prerequisites) ? task.unresolved_prerequisites : [];
            }
            const deps = Array.isArray(task.blocked_by) ? task.blocked_by : [];
            return deps.filter(d => !isDepSatisfied(d, allTasks));
        }

        function scrollToTask(code, e) {
            if (e) e.preventDefault();
            const safeUpper = safeTaskCode(code)?.toUpperCase();
            const el = safeUpper ? document.getElementById('task-card-' + safeUpper) : null;
            if (el) {
                el.scrollIntoView({ behavior: 'smooth', block: 'center' });
                el.style.borderColor = 'var(--accent)';
                el.style.boxShadow = '0 0 15px var(--accent-glow)';
                setTimeout(() => {
                    el.style.borderColor = '';
                    el.style.boxShadow = '';
                }, 2000);
            } else {
                showToast('Target task ' + String(code ?? '') + ' not found on board', true);
            }
        }

        function setTaskCli(code, provider, e) {
            if (e) e.stopPropagation();
            window.openAgentMenuTaskCode = null;
            duskyFetch(taskApiUrl(code, '/provider'), {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ provider: provider || null })
            })
            .then(r => {
                if (!r.ok) return r.json().then(j => { throw new Error(j.error || 'Server error'); });
                return r.json();
            })
            .then(res => {
                showToast('Task ' + code + ' agent set to ' + res.effective_provider, false);
                refreshBoard();
            })
            .catch(err => {
                showToast('Failed to update agent for ' + code + ': ' + err.message, true);
                refreshBoard();
            });
        }

        function isWorkflowCompleted(t) {
            const st = (t.stage || t.status || 'TASK_CREATED').toUpperCase().trim();
            const rawStatus = (t.status || 'TASK_CREATED').toUpperCase().trim();
            return st === 'COMPLETED' || st === 'TASK_COMPLETED' || st === 'DONE'
                || rawStatus === 'COMPLETED' || rawStatus === 'TASK_COMPLETED' || rawStatus === 'CLOSED';
        }

        function getTaskLane(t, allTasks) {
            const st = (t.stage || t.status || 'TASK_CREATED').toUpperCase().trim();
            const rawStatus = (t.status || 'TASK_CREATED').toUpperCase().trim();
            if (t.queued) return 'TODO';
            const unsatisfiedDeps = getTaskUnresolvedDeps(t, allTasks);
            const isFailedStatus = ['BLOCKED', 'FAILED', 'TIMED_OUT', 'VERIFY_FAIL', 'QUALITY_GATE_FAIL'].includes(rawStatus)
                || ['BLOCKED', 'FAILED', 'TIMED_OUT'].includes(st);
            const isAttnRequired = t.userInput === 'REQUIRED';

            if (isWorkflowCompleted(t)) {
                return 'COMPLETED';
            }
            if ((isFailedStatus || isAttnRequired) && !(!t.paused && t.pid)) {
                return 'BLOCKED';
            }
            if (st === 'REVIEW' || st === 'REVIEW_DONE' || st === 'IN_REVIEW' || rawStatus === 'REVIEW_DONE' || rawStatus === 'OBSERVATION_DONE' || rawStatus === 'QUALITY_GATE_PASS') {
                return 'REVIEW';
            }
            if (st === 'IN_PROGRESS' || st === 'TASK_STARTED' || st === 'RUNNING' || (!t.paused && t.pid)) {
                return 'IN_PROGRESS';
            }
            return 'TODO';
        }

        function boardTaskPriority(task) {
            return (task.priority || '').trim().toUpperCase() || 'HIGH';
        }

        function boardTaskStatus(task) {
            return String(task.status || 'TASK_CREATED').toUpperCase().trim() || 'TASK_CREATED';
        }

        function formatWorkflowStatusLabel(status) {
            return String(status || 'TASK_CREATED').replace(/_/g, ' ');
        }

        const BOARD_PRIORITY_OPTIONS = [
            { value: '', label: 'All priorities' },
            { value: 'HIGH', label: 'High' },
            { value: 'MEDIUM', label: 'Medium' },
            { value: 'LOW', label: 'Low' },
        ];

        const SESSION_MODE_OPTIONS = [
            { value: 'build', label: 'Build — reuse req/design/implement; fresh gates (Default)' },
            { value: 'plan-build', label: 'Plan + Build — 2 sessions (plan vs implement); fresh gates' },
            { value: 'isolated', label: 'Isolated — fresh stateless session for every stage' },
            { value: 'single', label: 'Single — one shared session across all stages' },
        ];

        const DUSKY_SELECT_META = {
            'board-priority-filter': {
                wrapperId: 'board-priority-dropdown',
                triggerId: 'board-priority-trigger',
                labelId: 'board-priority-label',
                menuId: 'board-priority-menu',
            },
            'board-status-filter': {
                wrapperId: 'board-status-dropdown',
                triggerId: 'board-status-trigger',
                labelId: 'board-status-label',
                menuId: 'board-status-menu',
            },
            'setting-theme': {
                wrapperId: 'setting-theme-dropdown',
                triggerId: 'setting-theme-trigger',
                labelId: 'setting-theme-label',
                menuId: 'setting-theme-menu',
            },
            'setting-provider': {
                wrapperId: 'setting-provider-dropdown',
                triggerId: 'setting-provider-trigger',
                labelId: 'setting-provider-label',
                menuId: 'setting-provider-menu',
            },
            'setting-session-mode': {
                wrapperId: 'setting-session-mode-dropdown',
                triggerId: 'setting-session-mode-trigger',
                labelId: 'setting-session-mode-label',
                menuId: 'setting-session-mode-menu',
            },
            'setting-observation-mode': {
                wrapperId: 'setting-observation-mode-dropdown',
                triggerId: 'setting-observation-mode-trigger',
                labelId: 'setting-observation-mode-label',
                menuId: 'setting-observation-mode-menu',
            },
            'task-repo': {
                wrapperId: 'task-repo-dropdown',
                triggerId: 'task-repo-trigger',
                labelId: 'task-repo-label',
                menuId: 'task-repo-menu',
            },
            'artifact-sort-order': {
                wrapperId: 'artifact-sort-order-dropdown',
                triggerId: 'artifact-sort-order-trigger',
                labelId: 'artifact-sort-order-label',
                menuId: 'artifact-sort-order-menu',
            },
        };

