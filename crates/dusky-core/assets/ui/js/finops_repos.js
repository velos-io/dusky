        let currentFinOpsScope = 'project';
        let currentFinOpsProjectRoot = null;
        let currentFinOpsProjectName = null;
        let currentFinOpsTaskCode = null;
        let finopsRequestSeq = 0;

        function syncFinOpsScopeButtons() {
            const projBtn = document.getElementById('finops-scope-project');
            const globBtn = document.getElementById('finops-scope-global');
            const isGlobal = currentFinOpsScope === 'global';
            if (projBtn) {
                projBtn.classList.toggle('active', !isGlobal);
                projBtn.setAttribute('aria-selected', String(!isGlobal));
            }
            if (globBtn) {
                globBtn.classList.toggle('active', isGlobal);
                globBtn.setAttribute('aria-selected', String(isGlobal));
            }
        }

        function setFinOpsScope(scope) {
            currentFinOpsScope = (scope === 'global') ? 'global' : 'project';
            currentFinOpsProjectRoot = null;
            currentFinOpsProjectName = null;
            currentFinOpsTaskCode = null;
            syncFinOpsScopeButtons();
            refreshFinOpsModal();
        }

        function navigateFinOpsBack() {
            if (currentFinOpsScope === 'global') {
                if (currentFinOpsTaskCode) {
                    currentFinOpsTaskCode = null;
                } else if (currentFinOpsProjectRoot) {
                    currentFinOpsProjectRoot = null;
                    currentFinOpsProjectName = null;
                }
            } else {
                currentFinOpsTaskCode = null;
            }
            refreshFinOpsModal();
        }

        function formatTokenCount(n) {
            const num = Number(n || 0);
            if (!Number.isFinite(num) || num <= 0) return '0';
            if (num >= 1000000) return (num / 1000000).toFixed(2) + 'M';
            if (num >= 1000) return (num / 1000).toFixed(1) + 'k';
            return String(Math.round(num));
        }

        function formatUsdCost(usd, hasCost) {
            if (hasCost === false || usd === null || usd === undefined || !Number.isFinite(Number(usd))) {
                return '-';
            }
            const val = Number(usd);
            if (val === 0) return '$0.0000';
            if (val < 0.01) return '$' + val.toFixed(4);
            return '$' + val.toFixed(3);
        }

        function updateFinOpsHeaderBadge(overview) {
            const badge = document.getElementById('finops-header-badge');
            if (!badge || !overview) return;
            if (Number(overview.total_cost_usd || 0) > 0) {
                badge.textContent = formatUsdCost(overview.total_cost_usd, true);
                if (badge.style) badge.style.display = 'inline';
            } else if (Number(overview.total_tokens || 0) > 0) {
                badge.textContent = formatTokenCount(overview.total_tokens);
                if (badge.style) badge.style.display = 'inline';
            } else {
                badge.textContent = '';
                if (badge.style) badge.style.display = 'none';
            }
        }

        function openFinOpsModal(taskCode, opts) {
            const options = opts || {};
            const trimmedTask = (taskCode && String(taskCode).trim()) ? String(taskCode).trim() : null;
            if (options.scope === 'global') {
                currentFinOpsScope = 'global';
                currentFinOpsProjectRoot = options.projectRoot || null;
                currentFinOpsProjectName = options.projectName || null;
                currentFinOpsTaskCode = trimmedTask;
            } else if (trimmedTask) {
                currentFinOpsScope = 'project';
                currentFinOpsProjectRoot = null;
                currentFinOpsProjectName = null;
                currentFinOpsTaskCode = trimmedTask;
            } else {
                currentFinOpsScope = options.scope === 'global' ? 'global' : 'project';
                currentFinOpsProjectRoot = null;
                currentFinOpsProjectName = null;
                currentFinOpsTaskCode = null;
            }
            syncFinOpsScopeButtons();
            const modal = document.getElementById('finops-modal');
            if (modal) modal.classList.add('open');
            refreshFinOpsModal();
        }

        function closeFinOpsModal() {
            const modal = document.getElementById('finops-modal');
            if (modal) modal.classList.remove('open');
        }

        let docsFrameLoaded = false;
        function openDocsModal() {
            const modal = document.getElementById('docs-modal');
            const frame = document.getElementById('docs-modal-frame');
            if (frame && !docsFrameLoaded) {
                frame.src = '/docs';
                docsFrameLoaded = true;
            }
            if (modal) modal.classList.add('open');
        }

        function closeDocsModal() {
            const modal = document.getElementById('docs-modal');
            if (modal) modal.classList.remove('open');
        }

        function renderFinOpsKpis(inputTokens, outputTokens, cacheRead, cacheWrite, costUsd, hasCost) {
            const inEl = document.getElementById('finops-kpi-input');
            const outEl = document.getElementById('finops-kpi-output');
            const cacheEl = document.getElementById('finops-kpi-cache');
            const costEl = document.getElementById('finops-kpi-cost');
            if (inEl) inEl.textContent = formatTokenCount(inputTokens);
            if (outEl) outEl.textContent = formatTokenCount(outputTokens);
            if (cacheEl) {
                const denom = Number(inputTokens || 0) + Number(cacheRead || 0);
                const hitPct = denom > 0 ? Math.round((Number(cacheRead || 0) / denom) * 100) : 0;
                cacheEl.textContent = formatTokenCount(cacheRead) + ' / ' + formatTokenCount(cacheWrite) + (hitPct > 0 ? ' (' + hitPct + '% hit)' : '');
            }
            if (costEl) costEl.textContent = formatUsdCost(costUsd, hasCost);
        }

        function renderFinOpsTaskTable(container, list, projectRootAttr) {
            if (list.length === 0) {
                container.innerHTML = '<div class="empty-placeholder">No FinOps token telemetry recorded yet. Run a task with <code>dusky --flow</code> to capture zero-proxy provider token usage.</div>';
                return;
            }
            const projAttr = projectRootAttr ? ' data-finops-project="' + escapeHtml(projectRootAttr) + '"' : '';
            const rowsHtml = list.map(item => {
                const modelsText = Array.isArray(item.models) && item.models.length > 0 ? item.models.join(', ') : '-';
                return '<tr>'
                    + '<td><button type="button" class="finops-task-link" data-finops-task="' + escapeHtml(item.task_code) + '"' + projAttr + '>' + escapeHtml(item.task_code) + '</button></td>'
                    + '<td class="num">' + escapeHtml(String(item.runs || 0)) + ' / ' + escapeHtml(String(item.stages_recorded || 0)) + '</td>'
                    + '<td><code>' + escapeHtml(modelsText) + '</code></td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.input_tokens)) + '</td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.output_tokens)) + '</td>'
                    + '<td class="num">' + escapeHtml(formatTokenCount(item.cache_read_tokens)) + '</td>'
                    + '<td class="num"><strong>' + escapeHtml(formatTokenCount(item.total_tokens)) + '</strong></td>'
                    + '<td class="num">' + escapeHtml(formatUsdCost(item.cost_usd, item.has_cost)) + '</td>'
                    + '</tr>';
            }).join('');
            container.innerHTML = '<table class="finops-table">'
                + '<thead><tr><th>Task</th><th class="num">Runs / Stages</th><th>Models</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Total</th><th class="num">Est. Cost</th></tr></thead>'
                + '<tbody>' + rowsHtml + '</tbody></table>';
        }

        function loadFinOpsTaskStageDetailView(seq, { titleEl, backBtn, subtitleEl, container }) {
            const code = currentFinOpsTaskCode;
            const isGlobalTask = currentFinOpsScope === 'global' && currentFinOpsProjectRoot;
            if (titleEl) {
                titleEl.textContent = isGlobalTask && currentFinOpsProjectName
                    ? 'FinOps Telemetry — ' + currentFinOpsProjectName + ' / ' + code
                    : 'FinOps Telemetry — ' + code;
            }
            if (backBtn) {
                backBtn.textContent = isGlobalTask && currentFinOpsProjectName
                    ? '← ' + currentFinOpsProjectName
                    : '← All Tasks';
                if (backBtn.style) backBtn.style.display = 'inline-flex';
            }
            const url = isGlobalTask
                ? '/api/tasks/' + encodeURIComponent(code) + '/finops?scope=global&project=' + encodeURIComponent(currentFinOpsProjectRoot)
                : '/api/tasks/' + encodeURIComponent(code) + '/finops';
            duskyFetch(url)
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load FinOps data for ' + code);
                    return r.json();
                })
                .then(detail => {
                    if (seq !== finopsRequestSeq) return;
                    const s = detail.summary || {};
                    renderFinOpsKpis(s.input_tokens, s.output_tokens, s.cache_read_tokens, s.cache_write_tokens, s.cost_usd, s.has_cost);
                    if (subtitleEl) {
                        const models = Array.isArray(s.models) && s.models.length > 0 ? s.models.join(', ') : 'No models recorded yet';
                        const projPrefix = isGlobalTask ? 'Project: ' + currentFinOpsProjectRoot + ' • ' : '';
                        subtitleEl.textContent = projPrefix + 'Runs: ' + (s.runs || 0) + ' • Phases: ' + (s.stages_recorded || 0) + ' • Models: ' + models;
                    }
                    const phases = Array.isArray(detail.phases) ? detail.phases : [];
                    if (!container) return;
                    if (phases.length === 0) {
                        container.innerHTML = '<div class="empty-placeholder">No token telemetry recorded for ' + escapeHtml(code) + ' yet. Run this task via <code>dusky --flow</code> to populate FinOps data.</div>';
                        return;
                    }
                    const rowsHtml = phases.map(p => {
                        return '<tr>'
                            + '<td><strong>' + escapeHtml(p.phase) + '</strong></td>'
                            + '<td>' + escapeHtml(p.status) + '</td>'
                            + '<td><code>' + escapeHtml(p.model || '-') + '</code></td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.input_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.output_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.cache_read_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(p.cache_write_tokens)) + '</td>'
                            + '<td class="num"><strong>' + escapeHtml(formatTokenCount(p.total_tokens)) + '</strong></td>'
                            + '<td class="num">' + escapeHtml(formatUsdCost(p.cost_usd, p.cost_usd !== null && p.cost_usd !== undefined)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatDurationMs(p.duration_ms)) + '</td>'
                            + '</tr>';
                    }).join('');
                    container.innerHTML = '<table class="finops-table">'
                        + '<thead><tr><th>Phase</th><th>Status</th><th>Model</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Cache Write</th><th class="num">Total</th><th class="num">Est. Cost</th><th class="num">Duration</th></tr></thead>'
                        + '<tbody>' + rowsHtml + '</tbody></table>';
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsGlobalProjectTasksView(seq, { titleEl, backBtn, subtitleEl, container }) {
            const projRoot = currentFinOpsProjectRoot;
            const projLabel = currentFinOpsProjectName || projRoot;
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — ' + projLabel;
            if (backBtn) {
                backBtn.textContent = '← All Projects';
                if (backBtn.style) backBtn.style.display = 'inline-flex';
            }
            duskyFetch('/api/finops?scope=global&project=' + encodeURIComponent(projRoot))
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load project FinOps telemetry');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const list = Array.isArray(overview.tasks) ? overview.tasks : [];
                    const anyCost = list.some(item => item && item.has_cost);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (subtitleEl) {
                        subtitleEl.textContent = 'Project: ' + projRoot + ' • Tasks: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + ' • Click any task for per-stage spend.';
                    }
                    if (container) renderFinOpsTaskTable(container, list, projRoot);
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading project FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsGlobalProjectsOverview(seq, { titleEl, backBtn, subtitleEl, container }) {
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — Global (All Projects)';
            if (backBtn && backBtn.style) backBtn.style.display = 'none';
            duskyFetch('/api/finops?scope=global')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load global FinOps overview');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const projects = Array.isArray(overview.projects) ? overview.projects : [];
                    const anyCost = Boolean(overview.has_cost) || projects.some(p => p && p.has_cost);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (subtitleEl) {
                        const storeHint = overview.store_path ? ' • Store: ' + overview.store_path : '';
                        subtitleEl.textContent = 'Projects: ' + (overview.tracked_projects || 0) + ' • Tasks: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + storeHint;
                    }
                    if (!container) return;
                    if (projects.length === 0) {
                        container.innerHTML = '<div class="empty-placeholder">No global FinOps telemetry recorded in <code>~/.dusky/finops.db</code> yet. Run a task with <code>dusky --flow</code> from any repository to populate cross-project telemetry.</div>';
                        return;
                    }
                    const rowsHtml = projects.map(proj => {
                        const modelsText = Array.isArray(proj.models) && proj.models.length > 0 ? proj.models.join(', ') : '-';
                        const currentBadge = proj.is_current_project ? '<span class="finops-current-pill">Current</span>' : '';
                        return '<tr>'
                            + '<td><button type="button" class="finops-task-link" data-finops-project="' + escapeHtml(proj.project_root) + '" data-finops-project-name="' + escapeHtml(proj.project_name) + '">' + escapeHtml(proj.project_name) + '</button>' + currentBadge + '<span class="finops-project-subpath" title="' + escapeHtml(proj.project_root) + '">' + escapeHtml(proj.project_root) + '</span></td>'
                            + '<td class="num">' + escapeHtml(String(proj.tracked_tasks || 0)) + ' / ' + escapeHtml(String(proj.stages_recorded || 0)) + '</td>'
                            + '<td><code>' + escapeHtml(modelsText) + '</code></td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.input_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.output_tokens)) + '</td>'
                            + '<td class="num">' + escapeHtml(formatTokenCount(proj.cache_read_tokens)) + '</td>'
                            + '<td class="num"><strong>' + escapeHtml(formatTokenCount(proj.total_tokens)) + '</strong></td>'
                            + '<td class="num">' + escapeHtml(formatUsdCost(proj.cost_usd, proj.has_cost)) + '</td>'
                            + '</tr>';
                    }).join('');
                    container.innerHTML = '<table class="finops-table">'
                        + '<thead><tr><th>Project</th><th class="num">Tasks / Stages</th><th>Models</th><th class="num">Input</th><th class="num">Output</th><th class="num">Cache Read</th><th class="num">Total</th><th class="num">Est. Cost</th></tr></thead>'
                        + '<tbody>' + rowsHtml + '</tbody></table>';
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading global FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function loadFinOpsCurrentProjectOverview(seq, { titleEl, backBtn, subtitleEl, container }) {
            if (titleEl) titleEl.textContent = 'FinOps Telemetry — This Project';
            if (backBtn && backBtn.style) backBtn.style.display = 'none';
            duskyFetch('/api/finops')
                .then(r => {
                    if (!r.ok) throw new Error('Failed to load workspace FinOps overview');
                    return r.json();
                })
                .then(overview => {
                    if (seq !== finopsRequestSeq) return;
                    const list = Array.isArray(overview.tasks) ? overview.tasks : [];
                    const anyCost = list.some(item => item && item.has_cost);
                    updateFinOpsHeaderBadge(overview);
                    renderFinOpsKpis(
                        overview.total_input_tokens,
                        overview.total_output_tokens,
                        overview.total_cache_read_tokens,
                        overview.total_cache_write_tokens,
                        overview.total_cost_usd,
                        anyCost
                    );
                    if (titleEl && overview.project_name) {
                        titleEl.textContent = 'FinOps Telemetry — ' + overview.project_name;
                    }
                    if (subtitleEl) {
                        const projHint = overview.project_root ? 'Project: ' + overview.project_root + ' • ' : '';
                        subtitleEl.textContent = projHint + 'Tasks with telemetry: ' + (overview.tracked_tasks || 0) + ' • Total tokens: ' + formatTokenCount(overview.total_tokens) + ' • Click any task to inspect per-stage spend.';
                    }
                    if (container) renderFinOpsTaskTable(container, list, null);
                })
                .catch(err => {
                    if (seq !== finopsRequestSeq) return;
                    if (container) container.innerHTML = '<div class="empty-placeholder">Error loading FinOps telemetry: ' + escapeHtml(err.message) + '</div>';
                });
        }

        function refreshFinOpsModal() {
            const seq = ++finopsRequestSeq;
            const elements = {
                titleEl: document.getElementById('finops-modal-title'),
                backBtn: document.getElementById('finops-back-btn'),
                subtitleEl: document.getElementById('finops-subtitle'),
                container: document.getElementById('finops-table-container'),
            };
            syncFinOpsScopeButtons();
            if (elements.container) {
                elements.container.innerHTML = '<div class="empty-placeholder">Loading FinOps telemetry...</div>';
            }
            if (currentFinOpsTaskCode) {
                loadFinOpsTaskStageDetailView(seq, elements);
                return;
            }
            if (currentFinOpsScope === 'global' && currentFinOpsProjectRoot) {
                loadFinOpsGlobalProjectTasksView(seq, elements);
                return;
            }
            if (currentFinOpsScope === 'global') {
                loadFinOpsGlobalProjectsOverview(seq, elements);
                return;
            }
            loadFinOpsCurrentProjectOverview(seq, elements);
        }

        function updateReposHeaderBadge(repos) {
            const badge = document.getElementById('repos-header-badge');
            if (!badge) return;
            const list = Array.isArray(repos) ? repos : [];
            if (list.length > 1) {
                const selCount = list.filter(r => r.selected).length;
                badge.textContent = selCount + '/' + list.length;
                badge.style.display = 'inline';
            } else {
                badge.style.display = 'none';
            }
        }

        window.selectedNewTaskRepoIds = [];

        function renderNewTaskRepoTags() {
            const tagsEl = document.getElementById('task-repo-tags');
            if (!tagsEl) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            const selectedIds = Array.isArray(window.selectedNewTaskRepoIds) ? window.selectedNewTaskRepoIds : [];
            tagsEl.innerHTML = selectedIds.map((rid, idx) => {
                const repo = repos.find(r => String(r.id) === String(rid));
                if (!repo) return '';
                const colorIdx = ((Number(repo.color_index || 0) % 7) + 7) % 7;
                const safeId = escapeHtml(String(repo.id));
                const safeName = escapeHtml(String(repo.name));
                const roleTitle = idx === 0 ? 'Primary repository (hosts task artefacts)' : 'Additional scoped repository';
                const removeBtn = selectedIds.length > 1
                    ? '<button type="button" class="repo-tag-remove" onclick="removeNewTaskRepoTag(\'' + safeId + '\')" title="Remove ' + safeName + ' from task scope" aria-label="Remove ' + safeName + '">&times;</button>'
                    : '';
                return '<span class="repo-tag-chip" data-repo-tag="' + safeId + '" title="' + escapeHtml(roleTitle + ' — ' + repo.path) + '">'
                    + '<span class="repo-swatch" style="background:var(--repo-pastel-' + colorIdx + ');"></span>'
                    + '<span>' + safeName + '</span>'
                    + removeBtn
                    + '</span>';
            }).join('');
        }

        function handleAddTaskRepoFromSelect(repoId) {
            const rid = String(repoId || '').trim();
            if (!rid) return;
            if (!Array.isArray(window.selectedNewTaskRepoIds)) window.selectedNewTaskRepoIds = [];
            if (!window.selectedNewTaskRepoIds.includes(rid)) {
                window.selectedNewTaskRepoIds.push(rid);
            }
            syncNewTaskRepoPicker();
        }

        function removeNewTaskRepoTag(repoId) {
            const rid = String(repoId || '').trim();
            if (!Array.isArray(window.selectedNewTaskRepoIds) || window.selectedNewTaskRepoIds.length <= 1) return;
            window.selectedNewTaskRepoIds = window.selectedNewTaskRepoIds.filter(id => String(id) !== rid);
            syncNewTaskRepoPicker();
        }

        function syncNewTaskRepoPicker() {
            const group = document.getElementById('task-repo-group');
            const select = document.getElementById('task-repo');
            const dropdown = document.getElementById('task-repo-dropdown');
            if (!group || !select) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            if (repos.length <= 1) {
                group.hidden = true;
                window.selectedNewTaskRepoIds = [];
                select.innerHTML = '';
                syncDuskySelectUi('task-repo', []);
                renderNewTaskRepoTags();
                return;
            }
            group.hidden = false;
            const validIds = new Set(repos.map(r => String(r.id)));
            window.selectedNewTaskRepoIds = (Array.isArray(window.selectedNewTaskRepoIds) ? window.selectedNewTaskRepoIds : [])
                .map(String)
                .filter(id => validIds.has(id));
            if (window.selectedNewTaskRepoIds.length === 0) {
                const defaultRepo = repos.find(r => r.selected) || repos[0];
                if (defaultRepo) window.selectedNewTaskRepoIds = [String(defaultRepo.id)];
            }
            renderNewTaskRepoTags();
            const remaining = repos.filter(r => !window.selectedNewTaskRepoIds.includes(String(r.id)));
            if (dropdown) dropdown.style.display = remaining.length > 0 ? '' : 'none';
            const opts = [{ value: '', label: '+ Add repository to scope...' }].concat(
                remaining.map(r => ({ value: String(r.id), label: String(r.name) }))
            );
            select.innerHTML = opts.map(o => '<option value="' + escapeHtml(o.value) + '">' + escapeHtml(o.label) + '</option>').join('');
            select.value = '';
            syncDuskySelectUi('task-repo', opts);
            syncNewTaskWorktreePicker();
        }

        function renderRepositoriesList() {
            const container = document.getElementById('repos-list');
            if (!container) return;
            const repos = Array.isArray(window.registeredRepositories) ? window.registeredRepositories : [];
            if (repos.length === 0) {
                container.innerHTML = '<div class="empty-placeholder">No repositories registered yet. Add a Git project folder below.</div>';
                return;
            }
            container.innerHTML = repos.map(r => {
                const colorIdx = ((Number(r.color_index || 0) % 7) + 7) % 7;
                const safeId = escapeHtml(String(r.id));
                const safeName = escapeHtml(String(r.name));
                const safePath = escapeHtml(String(r.path));
                const checked = r.selected ? 'checked' : '';
                const isEditing = window.editingRepoId === String(r.id);
                const nameArea = isEditing
                    ? '<div style="display:flex; gap:0.35rem; align-items:center;"><input type="text" id="repo-rename-input-' + safeId + '" value="' + safeName + '" style="padding:0.2rem 0.45rem; font-size:0.82rem; border-radius:5px; border:1px solid var(--border); background:var(--bg-surface); color:var(--text-main); flex:1;" onkeydown="handleRepoRenameKeydown(event, \'' + safeId + '\')" /><button type="button" class="action-btn btn-primary" style="padding:0.2rem 0.5rem; font-size:0.72rem;" onclick="saveRepositoryRename(\'' + safeId + '\')">Save</button><button type="button" class="action-btn" style="padding:0.2rem 0.45rem; font-size:0.72rem;" onclick="cancelRepositoryRename()">Cancel</button></div>'
                    : '<div style="font-weight:600; font-size:0.86rem;">' + safeName + '</div>';
                return '<div class="repo-list-row" data-repo-row="' + safeId + '">'
                    + '<div class="repo-list-main">'
                    + '<input type="checkbox" ' + checked + ' onchange="toggleRepositorySelected(\'' + safeId + '\', this.checked)" aria-label="Show tasks from ' + safeName + '" style="cursor:pointer;" />'
                    + '<span class="repo-swatch" style="background:var(--repo-pastel-' + colorIdx + '); width:12px; height:12px;" title="Assigned card colour"></span>'
                    + '<div style="min-width:0; flex:1;">' + nameArea + '<span class="repo-path-mono" title="' + safePath + '">' + safePath + '</span></div>'
                    + '</div>'
                    + '<div style="display:flex; gap:0.35rem; flex-shrink:0;">'
                    + (!isEditing ? '<button type="button" class="action-btn" style="padding:0.25rem 0.5rem; font-size:0.75rem;" onclick="startRepositoryRename(\'' + safeId + '\')">Rename</button>' : '')
                    + '<button type="button" class="action-btn" style="padding:0.25rem 0.5rem; font-size:0.75rem; color:#ef4444;" onclick="deleteRepository(\'' + safeId + '\')">Remove</button>'
                    + '</div>'
                    + '</div>';
            }).join('');
        }

        function loadRepositories() {
            return duskyFetch('/api/repositories')
                .then(r => r.ok ? r.json() : [])
                .then(repos => {
                    window.registeredRepositories = Array.isArray(repos) ? repos : [];
                    updateReposHeaderBadge(window.registeredRepositories);
                    renderRepositoriesList();
                    syncNewTaskRepoPicker();
                    return window.registeredRepositories;
                })
                .catch(() => []);
        }

        function openReposModal() {
            const modal = document.getElementById('repos-modal');
            if (modal) modal.classList.add('open');
            const errEl = document.getElementById('repo-form-error');
            if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
            loadRepositories();
        }

        function closeReposModal() {
            const modal = document.getElementById('repos-modal');
            if (modal) modal.classList.remove('open');
        }

        function handleAddRepository(e) {
            e.preventDefault();
            const errEl = document.getElementById('repo-form-error');
            if (errEl) { errEl.hidden = true; errEl.textContent = ''; }
            const nameInput = document.getElementById('repo-name-input');
            const pathInput = document.getElementById('repo-path-input');
            const name = nameInput ? nameInput.value.trim() : '';
            const path = pathInput ? pathInput.value.trim() : '';
            duskyFetch('/api/repositories', {
                method: 'POST',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: name, path: path, selected: true })
            })
            .then(async r => {
                const data = await r.json().catch(() => ({}));
                if (!r.ok) throw new Error(data.error || ('Failed to add repository (HTTP ' + r.status + ')'));
                return data;
            })
            .then(rec => {
                if (nameInput) nameInput.value = '';
                if (pathInput) pathInput.value = '';
                showToast('Added repository: ' + (rec.name || name), false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => {
                if (errEl) {
                    errEl.textContent = err.message || 'Could not register repository';
                    errEl.hidden = false;
                }
            });
        }

        function toggleRepositorySelected(id, selected) {
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'PATCH',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ selected: Boolean(selected) })
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to update repository');
                }
                return r.json();
            })
            .then(() => loadRepositories().then(() => fetchTasks()))
            .catch(err => {
                showToast(err.message || 'Failed to update repository', true);
                loadRepositories();
            });
        }

        window.editingRepoId = null;

        function startRepositoryRename(id) {
            window.editingRepoId = String(id);
            renderRepositoriesList();
            const inp = document.getElementById('repo-rename-input-' + id);
            if (inp) { inp.focus(); inp.select(); }
        }

        function cancelRepositoryRename() {
            window.editingRepoId = null;
            renderRepositoriesList();
        }

        function handleRepoRenameKeydown(ev, id) {
            if (ev.key === 'Enter') {
                ev.preventDefault();
                saveRepositoryRename(id);
            } else if (ev.key === 'Escape') {
                ev.preventDefault();
                cancelRepositoryRename();
            }
        }

        function saveRepositoryRename(id) {
            const inp = document.getElementById('repo-rename-input-' + id);
            const trimmed = inp ? inp.value.trim() : '';
            if (!trimmed) {
                showToast('Repository name must not be empty', true);
                return;
            }
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'PATCH',
                headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ name: trimmed })
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to rename repository');
                }
                return r.json();
            })
            .then(() => {
                window.editingRepoId = null;
                showToast('Renamed repository to ' + trimmed, false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => showToast(err.message || 'Failed to rename repository', true));
        }

        function deleteRepository(id) {
            const repo = (window.registeredRepositories || []).find(r => r.id === id);
            const label = repo ? repo.name : id;
            duskyFetch('/api/repositories/' + encodeURIComponent(id), {
                method: 'DELETE'
            })
            .then(async r => {
                if (!r.ok) {
                    const data = await r.json().catch(() => ({}));
                    throw new Error(data.error || 'Failed to remove repository');
                }
                showToast('Removed repository: ' + label, false);
                loadRepositories().then(() => fetchTasks());
            })
            .catch(err => showToast(err.message || 'Failed to remove repository', true));
        }

