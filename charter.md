# **Project proposal — WorkFlow Live**

I would build this as a **lightweight, local, agent-independent observability dashboard** for monitoring work-order execution across development projects.

The idea is not to introduce another project management system, but to give you an immediate visual answer to three questions:

- What is the agent currently working on?
- Which parts of the work order have already been completed?
- What remains before the work order is finished?

It should work alongside VS Code, Claude Code, Codex and CodeOS without becoming a dependency of any of them.

## **1. Dashboard concept**

Each project contains a vertical collection of work orders, each represented by its own horizontal execution workflow. The blocks are dynamically derived from the individual work-order plan, not from predefined software development stages.

## **WorkFlow Live**

Development workspace

Concept preview

**EvidenceAtlas**

WO-A2 · Canonical store

Completed

WO-A3 · Snapshot & inspection

Claude Code · In progress

2 of 5

WO-A4 · Editorial projection

Queued

**Adaptive Investment Intelligence**

WO-09 · Personal learning loop

Codex · In progress

Reported complete

Active

Pending

Waiting

**Interactive HTML concept:** Open WorkFlow Live dashboard prototype

I created a standalone dark-mode HTML prototype with animated active blocks, multiple projects and simulated execution. Use *Play demo* to see work progressing through the blocks. It does not yet connect to agents, and the displayed work-order statuses are illustrative.

The production design should remain equally minimal: no Kanban boards, Gantt charts, navigation sidebars, logs or unnecessary statistics.

## **2. How to capture agent progress**

Both Claude Code and Codex now provide hook mechanisms suitable for this purpose, including asynchronous execution that does not block normal agent work.&#x20;

[image](https://www.google.com/s2/favicons?domain=https://code.claude.com\&sz=32)

Claude Code Docs+1



There are four possible approaches.

| Approach                            | Accuracy                       | Agent interference | Resource consumption |
| ----------------------------------- | ------------------------------ | ------------------ | -------------------- |
| Native planning/task hooks          | High when plans are maintained | Very low           | Very low             |
| Session transcript monitoring       | Medium–high                    | None               | Low                  |
| File and command monitoring         | Medium–low                     | None               | Low                  |
| AI interpretation of agent activity | Variable                       | Low                | High                 |

**I recommend native planning hooks as the primary mechanism, supplemented by selected execution events.** No additional AI model should be involved.

### **Agent integration**

| Event                  | Claude Code                  | Codex                        |
| ---------------------- | ---------------------------- | ---------------------------- |
| Session starts         | `SessionStart`               | `SessionStart`               |
| Plan changes           | Task management tools        | `update_plan`                |
| Task starts            | Task status update           | `update_plan`                |
| Execution activity     | `PreToolUse` / `PostToolUse` | `PreToolUse` / `PostToolUse` |
| Task completes         | Task status update           | `update_plan`                |
| Agent stops responding | `Stop`                       | `Stop`                       |
| Session ends           | `SessionEnd`                 | `SessionEnd`                 |

Codex explicitly supports observing its `update_plan` tool through hooks. Claude Code exposes task lifecycle events and task-management activity.&#x20;

[image](https://www.google.com/s2/favicons?domain=https://learn.chatgpt.com\&sz=32)

ChatGPT Learn+1



The installed agent versions should be checked during implementation because hook and task-tool availability can vary between releases and execution environments.

## **3. Proposed solution architecture**

One-way observation. No execution instructions or feedback are sent to agents.

### **Technology stack**

| Component               | Recommended technology                     |
| ----------------------- | ------------------------------------------ |
| Backend                 | Rust                                       |
| Local HTTP server       | Axum                                       |
| Frontend                | Native HTML, CSS, JavaScript               |
| Real-time communication | Server-Sent Events (SSE)                   |
| Persistence             | Append-only JSONL + in-memory state        |
| Agent adapters          | Small Rust executable                      |
| Animation               | CSS                                        |
| Deployment              | Single local executable with embedded HTML |
| Dashboard address       | `localhost:8765`                           |

I would deliberately avoid React, Svelte, Docker, Electron, Node.js runtime and even SQLite initially. None is necessary for this application.

The dashboard can run in a separate browser window next to VS Code, with a VS Code extension considered only later.

## **4. Dynamic workflow generation**

This is the most important design element. The workflow must reflect the actual work-order execution plan rather than classify individual programming commands.

For example, the agent's initial plan might be:

```
WO-A3 — Snapshot and Inspection

1. Prepare SQLite projection
2. Implement Rust Parquet export
3. Implement and execute tests
4. Activate Power BI inspection
5. Smoke test and produce evidence
```

The dashboard automatically projects this plan into five blocks.

Workflow generated from the execution plan

If the agent discovers that an additional migration or remediation step is necessary, the workflow can dynamically insert that block.

The system should support parallel execution, revisiting previously completed blocks and plan revisions. It must not assume that agent work is always strictly linear.

### **Status semantics**

| Status                      | Visual representation                    |
| --------------------------- | ---------------------------------------- |
| Pending                     | Muted grey block                         |
| In progress                 | Blue outline with animated perimeter dot |
| Reported complete           | Subtle green with checkmark              |
| Blocked / awaiting approval | Amber outline                            |
| Failed                      | Red outline                              |
| Unknown / disconnected      | Dashed outline                           |

**Important limitation:** hooks reveal observable activity and reported task status, not what the model is privately reasoning about. The dashboard should show the last known phase and never fabricate progress or estimated completion percentages.

If no structured plan is available, show an unstructured activity state rather than inventing workflow blocks.

## **5. CodeOS compatibility**

Given your CodeOS governance approach, I would make WorkFlow Live an entirely independent companion utility.

| Responsibility         | Owner            |
| ---------------------- | ---------------- |
| Work-order definition  | CodeOS project   |
| Approved specification | CodeOS           |
| Execution planning     | Agent            |
| Live execution state   | WorkFlow Live    |
| Review findings        | CodeOS reviewers |
| Formal acceptance      | CodeOS           |
| Visual representation  | WorkFlow Live    |

The dashboard should read existing work orders and correlate them with agent sessions. Each execution needs an explicit association with a project, work-order ID and session ID.

An agent reporting that all implementation blocks are complete must **not** automatically imply CodeOS acceptance.

This preserves your separation between advisory observations, implementation evidence and governed decisions.

I would introduce no new mandatory governance stages, reviewer contracts or acceptance gates.

## **6. Resource consumption**

The application should be almost entirely event-driven.

Backend RAM target

# **10–25 MB**

Idle CPU target

# **\~0%**

Dashboard update target

# **<1 sec**

Additional LLM calls

# **0**

These are engineering targets, not measured benchmarks, and exclude browser memory consumption.

The hook adapters must fail open: if the dashboard crashes, is closed or becomes unavailable, agent execution must continue unaffected. Only minimal event metadata should be retained, not entire prompts, source code, tool outputs or transcripts.

## **7. Lean implementation backlog**

I would limit the initial project to five work orders.

| Work order | Scope                             | Demonstrable outcome                                                  |
| ---------- | --------------------------------- | --------------------------------------------------------------------- |
| **WO-01**  | Event contract and Rust collector | Receives and projects simulated workflow events                       |
| **WO-02**  | HTML dashboard and SSE            | Workflow blocks update live                                           |
| **WO-03**  | Claude Code adapter               | Real Claude Code session visualized                                   |
| **WO-04**  | Codex adapter                     | Real Codex session visualized                                         |
| **WO-05**  | CodeOS integration and resilience | Multiple projects, WO correlation, recovery and resource verification |

The most significant technical risk is reliable association between an agent's changing execution plan and the correct work order. I would resolve this before adding advanced visual functionality.

The HTML concept above has passed JavaScript syntax validation, but I could not perform a full browser execution test in the available environment.

## **8. Proposed solution charter**

> A developer receives a real-time, minimal visual representation of work-order execution across local software development projects. Workflows are dynamically derived from agent execution plans and updated through passive observation of agent events. The solution operates independently of agent execution and CodeOS governance, without additional LLM calls, mandatory process steps or execution authority.

I would develop **WorkFlow Live as a standalone project**, not as a CodeOS subsystem. That makes it reusable across all your existing and future projects, including those that do not use CodeOS.