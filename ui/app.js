// WorkFlow Live dashboard. All agent-supplied text is rendered with textContent only.
'use strict';
const TOKEN = document.querySelector('meta[name="wfl-token"]').content;
const root = document.getElementById('projects');
const conn = document.getElementById('conn');
let view = null;
// `/p/<project_id>` shows one project; `/` lists the enabled projects (no session data).
const PID = (location.pathname.match(/^\/p\/([A-Za-z0-9_.-]+)\/?$/) || [])[1] || null;
const STATE_URL = PID ? '/p/' + PID + '/state' : '/projects';
const STREAM_URL = PID ? '/p/' + PID + '/stream' : '/stream';

function el(tag, cls, txt) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (txt !== undefined && txt !== null) e.textContent = String(txt);
  return e;
}

function ago(us) {
  const s = Math.max(0, Math.round((view.now_us - us) / 1e6));
  if (s < 60) return s + 's ago';
  if (s < 3600) return Math.round(s / 60) + ' min ago';
  if (s < 86400) return Math.round(s / 3600) + ' h ago';
  return Math.round(s / 86400) + ' d ago';
}

const LIVENESS = {
  started: ['Started · waiting for your first prompt', ''],
  working: ['Working', 'live'],
  waiting_user: ['Turn ended · waiting for you', 'wait'],
  waiting_input: ['Waiting for input', 'wait'],
  quiet: ['No recent events', ''],
  disconnected: ['Unknown · no events for 30 min', ''],
  ended: ['Session ended', ''],
};
const PROVIDER = { claude: 'Claude Code', codex: 'Codex', sim: 'Simulator' };
const BLOCK = { pending: '○ Pending', in_progress: '● Reported in progress', completed: '✓ Reported complete', blocked: '◐ Reported blocked', unknown: '◌ Last known state (session not live)' };

const SOURCE = { env: 'WFL_WORK_ORDER', plan: 'plan', manual: 'manual assignment', agent: 'agent declaration' };
const hhmm = us => new Date(us / 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
// A closed execution segment (the agent switched work order with `wfl wo`).
const closedSegment = s => !!(s.segment && s.segment.end_us);

function sessionMeta(s, withUnassign) {
  const m = el('div', 'sess-meta');
  m.append(el('span', '', PROVIDER[s.provider] || s.provider), el('span', '', '·'));
  if (closedSegment(s)) {
    // Not the session's state: this part of it ended when the agent switched.
    m.append(el('span', '', 'Segment ended · ' + (s.segment.ended_by || 'switched') + ' at ' + hhmm(s.segment.end_us)));
  } else {
    let [label, cls] = LIVENESS[s.liveness] || [s.liveness, ''];
    if (s.liveness === 'waiting_input' && s.waiting_reason === 'permission') label = 'Waiting for your permission';
    if (s.liveness === 'waiting_input' && s.waiting_reason === 'question') label = 'Waiting for your answer';
    m.append(el('span', cls, label), el('span', '', '·'), el('span', '', 'last event ' + ago(s.last_seen_us)));
  }
  if (s.reported_complete) m.append(el('span', '', '·'), el('span', 'done', 'all tasks reported complete'));
  if (s.assoc_source) m.append(el('span', 'chip', 'linked via ' + (SOURCE[s.assoc_source] || s.assoc_source)));
  m.append(el('span', 'chip', s.session_short));
  if (s.segment) {
    const g = s.segment;
    const range = hhmm(g.start_us) + '–' + (g.end_us ? hhmm(g.end_us) : 'now');
    const chip = el('span', 'chip', 'segment ' + (g.index + 1) + '/' + g.count + ' · ' + range);
    chip.title = (g.started_by ? g.started_by + '. ' : '') + 'Same agent session; the agent switched work order with `wfl wo`.';
    m.append(chip);
  }
  if (withUnassign) {
    const b = el('button', 'link', 'unlink');
    b.title = s.segment ? 'Remove this segment from the work order' : 'Remove this session from the work order';
    b.onclick = () => assign(s.key, null, s.segment_start);
    m.append(b);
  }
  return m;
}

// WO-P14: the agent's own end-of-turn words, quoted and shortened (not verified).
function said(s) {
  if (!s.summary) return null;
  const box = el('div', 'said');
  box.append(el('span', 'src', 'Agent · end of turn ' + hhmm(s.summary.at_us)), el('q', '', s.summary.text));
  return box;
}

// WO-P14: what the hooks observed in this segment, as counts: activity, not progress.
function observedLine(s) {
  const o = s.observed;
  if (!o) return null;
  const n = (k, one, many) => (o[k] ? o[k] + ' ' + (o[k] === 1 ? one : many) : null);
  const LAST = { Explore: 'read/search', Implement: 'edit', Build: 'build', Test: 'test/check run', Git: 'git command', Other: 'other command' };
  const parts = [
    o.since_us ? 'since ' + hhmm(o.since_us) : null,
    o.turns ? o.turns + (o.turns === 1 ? ' turn' : ' turns') : null,
    n('explore', 'read/search', 'reads/searches'),
    n('implement', 'edit', 'edits'),
    n('build', 'build', 'builds'),
    n('test', 'test/check run', 'test/check runs'),
    n('git', 'git command', 'git commands'),
    n('other', 'other command', 'other commands'),
    o.last_label ? 'last: ' + LAST[o.last_label] + ' ' + ago(o.last_us) : null,
  ].filter(Boolean);
  const line = el('div', 'obs-line');
  line.append(el('span', 'src', 'Observed'), document.createTextNode(parts.join(' · ')));
  return line;
}

function track(s) {
  if (!s.blocks.length) {
    // No plan: say so plainly; the agent's words and the observed line follow.
    if (s.summary || s.observed) return el('div', 'noplan', 'No plan reported by the agent');
    return el('div', 'unstructured', 'Unstructured activity — no plan reported' + (s.last_tool ? ' · last tool: ' + s.last_tool : ''));
  }
  const t = el('div', 'track');
  s.blocks.forEach((b, i) => {
    if (i) t.append(el('div', 'connector'));
    const waiting = b.status === 'in_progress' && s.liveness === 'waiting_input';
    const step = el('div', 'step ' + b.status + (waiting ? ' waiting' : ''));
    const text = waiting ? '◐ Waiting for input' : b.status === 'unknown' && closedSegment(s) ? '◌ Last reported state (segment ended)' : BLOCK[b.status];
    step.append(el('div', 'label', b.label), el('div', 'status', text));
    t.append(step);
  });
  return t;
}

// "3 dropped (spool full), 1 unreadable" — every reason a loss was recorded for.
function lossText(l) {
  const parts = [];
  if (l.overflow) parts.push(l.overflow + ' dropped (spool full)');
  if (l.unreadable) parts.push(l.unreadable + ' unreadable');
  if (l.rejected) parts.push(l.rejected + ' rejected by the collector');
  return parts.join(', ');
}
const lossTotal = l => (l ? l.overflow + l.unreadable + l.rejected : 0);

function sessionBlock(s, withUnassign) {
  const wrap = el('div');
  wrap.append(sessionMeta(s, withUnassign));
  if (lossTotal(s.lost)) wrap.append(el('div', 'warn', '⚠ History incomplete: ' + lossTotal(s.lost) + ' event(s) lost — ' + lossText(s.lost)));
  if (s.earlier_removed) wrap.append(el('div', 'warn', '⚠ History incomplete: earlier activity of this session was removed by the storage limit'));
  if (s.conflict) wrap.append(el('div', 'warn', '⚠ ' + s.conflict));
  wrap.append(track(s));
  const words = said(s);
  if (words) wrap.append(words);
  const obs = observedLine(s);
  if (obs) wrap.append(obs);
  return wrap;
}

// Expanded history per WO key → number of pages loaded (kept across live re-renders).
const expanded = new Map();
const HISTORY_PAGE = 20;

async function loadHistory(w, box, before, pages) {
  const q = new URLSearchParams({ wo: w.key, before: String(before), limit: String(HISTORY_PAGE) });
  let page;
  try {
    const r = await fetch('/p/' + PID + '/history?' + q, { cache: 'no-store' });
    if (!r.ok) throw new Error(r.status);
    page = await r.json();
  } catch (e) {
    box.append(el('div', 'warn', 'Could not load earlier sessions'));
    return;
  }
  page.sessions.forEach(s => box.append(sessionBlock(s, true)));
  if (!page.next_before) return;
  if (pages > 1) return loadHistory(w, box, page.next_before, pages - 1);
  const more = el('button', 'link', 'Show more');
  more.onclick = () => {
    more.remove();
    expanded.set(w.key, (expanded.get(w.key) || 1) + 1);
    loadHistory(w, box, page.next_before, 1);
  };
  box.append(more);
}

// WO-P14: scope quoted from the WO file — what "done" means; never tracked or ticked off.
function scope(w) {
  const box = el('div', 'scope');
  box.append(el('span', 'src', 'Work order scope'));
  if (w.deliverable) box.append(el('div', 'deliv', w.deliverable));
  if (w.criteria.length) {
    const d = el('details');
    d.append(el('summary', '', w.criteria.length + (w.criteria.length === 1 ? ' acceptance criterion' : ' acceptance criteria')));
    const ol = el('ol');
    w.criteria.forEach(c => ol.append(el('li', '', c)));
    d.append(ol);
    box.append(d);
  }
  return box;
}

function woRow(w) {
  const row = el('div', 'wo' + (w.sessions.length ? '' : ' quiet'));
  const info = el('div');
  info.append(el('div', 'woid', w.id), el('div', 'woname', w.title || w.id));
  const meta = el('div', 'meta');
  meta.append(el('span', 'chip', 'Backlog: ' + (w.backlog_status || 'no status')));
  info.append(meta);
  if (w.discrepancy) info.append(el('div', 'warn', '⚠ ' + w.discrepancy));
  if (w.sessions.length && (w.deliverable || w.criteria.length)) info.append(scope(w));
  if (w.removed_by_limit) {
    info.append(el('div', 'warn', (w.removed_is_lower_bound ? 'At least ' : '') + w.removed_by_limit + ' older session(s) removed by the storage limit'));
  }
  row.append(info);
  const right = el('div', 'sessions');
  if (w.sessions.length) w.sessions.forEach(s => right.append(sessionBlock(s, true)));
  else right.append(el('div', 'empty', w.terminal ? '' : 'No observed agent session'));
  if (w.earlier_count) {
    const open = expanded.has(w.key);
    const toggle = el('button', 'link', open ? 'Hide earlier sessions' : 'Show ' + w.earlier_count + ' earlier session(s)');
    toggle.onclick = () => { if (open) expanded.delete(w.key); else expanded.set(w.key, 1); render(); };
    const box = el('div', 'history');
    right.append(toggle, box);
    if (open) loadHistory(w, box, w.sessions[w.sessions.length - 1].last_seen_us, expanded.get(w.key));
  }
  row.append(right);
  return row;
}

function renderOverview() {
  root.replaceChildren();
  document.getElementById('unassigned-section').hidden = true;
  const sec = el('section');
  const title = el('div', 'project');
  title.append(el('h2', '', 'Enabled projects'), el('small', '', 'open a project to see its work orders and sessions'));
  sec.append(title);
  const g = el('div', 'group');
  if (!view.projects.length) {
    g.append(el('div', 'placeholder', 'No projects enabled. Enable one with: wfl-hook install-claude <project-dir>'));
  }
  for (const p of view.projects) {
    const row = el('div', 'wo');
    const info = el('div');
    const a = el('a', 'woname', p.name);
    a.href = p.link;
    info.append(a, el('div', 'meta', p.id));
    row.append(info, el('div', 'empty', p.active_initiatives + ' active initiative(s)'));
    g.append(row);
  }
  sec.append(g);
  root.append(sec);
  if (view.unregistered_sessions) {
    root.append(el('div', 'empty', view.unregistered_sessions + ' recent session(s) ran in directories not enabled for WorkFlow Live — not shown.'));
  }
  if (view.lost_elsewhere) root.append(el('div', 'warn', '⚠ ' + view.lost_elsewhere + ' event(s) from directories not enabled were lost.'));
  if (view.unattributed_lost) root.append(el('div', 'warn', '⚠ ' + view.unattributed_lost + ' lost event(s) could not be attributed to any project.'));
}

function render() {
  if (!PID) return renderOverview();
  root.replaceChildren();
  const back = el('a', 'back', '← All projects');
  back.href = '/';
  root.append(back);
  if (!view.projects.length) {
    root.append(el('div', 'placeholder', 'This project has no active initiative.'));
  }
  for (const p of view.projects) {
    const sec = el('section');
    const live = p.initiatives.flatMap(i => i.work_orders).flatMap(w => w.sessions).filter(s => s.liveness === 'working').length;
    const title = el('div', 'project');
    title.append(el('h2', '', p.name), el('small', '', live + ' working'));
    sec.append(title);
    if (lossTotal(p.lost)) {
      sec.append(el('div', 'warn', '⚠ ' + lossTotal(p.lost) + ' event(s) of this project were lost while the collector was unavailable — ' + lossText(p.lost) + '. Affected sessions are marked; their history is incomplete.'));
    }
    if (p.unattributed_lost) {
      sec.append(el('div', 'warn', '⚠ ' + p.unattributed_lost + ' lost event(s) could not be attributed to any project.'));
    }
    if (p.unassigned_removed) {
      sec.append(el('div', 'warn', '⚠ ' + p.unassigned_removed + ' older unassigned session(s) of this project were removed by the storage limit.'));
    }
    if (p.unassigned_removed_unattributed) {
      sec.append(el('div', 'warn', '⚠ ' + p.unassigned_removed_unattributed + ' older unassigned session(s) that could not be attributed to a project (possibly including this one) were removed by the storage limit.'));
    }
    for (const i of p.initiatives) {
      sec.append(el('div', 'init', i.id));
      const g = el('div', 'group');
      i.work_orders.forEach(w => g.append(woRow(w)));
      sec.append(g);
    }
    root.append(sec);
  }
  const us = document.getElementById('unassigned-section');
  const box = document.getElementById('unassigned');
  box.replaceChildren();
  us.hidden = !view.unassigned.length;
  for (const s of view.unassigned) {
    const row = el('div', 'wo');
    const info = el('div');
    info.append(el('div', 'woid', 'UNASSIGNED'), el('div', 'woname', s.repo || 'unknown directory'));
    info.append(el('div', 'warn', s.unassigned_reason || ''));
    const right = el('div', 'sessions');
    right.append(sessionBlock(s, false));
    const a = el('div', 'assign');
    const sel = el('select');
    sel.append(el('option', '', 'Assign to work order…'));
    sel.firstChild.value = '';
    for (const o of view.assign_options) {
      const opt = el('option', '', o.label);
      opt.value = o.key;
      sel.append(opt);
    }
    const btn = el('button', '', 'Assign');
    btn.onclick = () => { if (sel.value) assign(s.key, sel.value, s.segment_start); };
    a.append(sel, btn);
    right.append(a);
    row.append(info, right);
    box.append(row);
  }
}

async function assign(session, wo, segment) {
  const r = await fetch('/assign', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + TOKEN },
    body: JSON.stringify({ project: PID, session, wo, segment: segment || null }),
  });
  if (!r.ok) alert('Assignment failed: ' + (await r.text()));
  refresh();
}

function setConn(ok, text) {
  conn.className = 'conn ' + (ok ? 'ok' : 'bad');
  conn.querySelector('span').textContent = text;
}

let pending = null;
async function refresh() {
  try {
    const r = await fetch(STATE_URL, { cache: 'no-store' });
    if (!r.ok) throw new Error(r.status);
    view = await r.json();
    render();
    setConn(true, 'Live');
  } catch (e) {
    setConn(false, 'Collector unreachable');
  }
}
function soon() {
  if (pending) return;
  pending = setTimeout(() => { pending = null; refresh(); }, 150);
}

const es = new EventSource(STREAM_URL);
es.addEventListener('changed', soon);
es.onopen = soon;
es.onerror = () => setConn(false, 'Reconnecting…');
setInterval(refresh, 30000); // ages and liveness move even without events
refresh();
