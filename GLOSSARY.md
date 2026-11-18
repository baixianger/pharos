---
summary: Pharos 使用 Channel 表示长期协作空间、Thread 表示空间内的具体话题；Project 和 Session 分别描述工作归属与 Agent 工作上下文。
---

# Pharos

Pharos connects people, Agents and their work across projects and machines. Collaboration spaces and Agent work contexts are different concepts.

## Language

**Channel**:
A persistent collaboration space with people and Agents as members, a main message stream, and child Threads. A Channel can relate to several Projects. An ordinary message without an explicit Agent recipient stays in its transcript.
_Avoid_: Group or Room as another parallel product entity; Thread when referring to the whole collaboration space.

**Thread**:
A conversation about a particular subject within exactly one Channel, with its own stable ID and message stream. A Thread can involve work in several Projects and does not require a formal task to exist. It may explicitly assign a responsible Agent for ordinary human messages.
Its history is available on demand through recent/ranged messages, complete snapshot reading and AI overview. History is not proactively injected into the Agent's Session; an overview is derived data and never replaces original messages.
_Avoid_: Topic as a second product name for the same subject conversation; Thread when referring to an entire Channel.

**Project**:
A GitHub repository, a local or remote folder, or a repository linked to its working folders. A Project may be associated with several Channels/Threads. Stable `projectIds` reference the existing Project registry. A GitHub remote locator and directory locations qualified by `hostId + path` are separate attributes; a path alone is not a global identity. One Project can have locations on multiple machines, including remote-only folders without GitHub. Existing `project_checkouts(host_device_id, project_id, checkout_path)` records one location per host/project; this does not claim same-host multiple-worktree support. By default, joining with a verified bound Session additively associates its owner-host working location, reusing the registry mapping or registering it once. Manual associations add extra resources. Unbound or missing workspace metadata stays unknown; leave/rebind never automatically removes associations. Registering a remote location does not mount it locally or grant execution access. An executing Session needs a verified local working directory on its owner host.

**Session**:
An Agent's working conversation and context. Participating in separate Channels or Threads does not by itself create separate Session contexts.

**Mention (`@`)**:
An explicit choice of message recipients, independent of whether the destination is a Channel or a Thread. It does not create a Thread or grant membership/Session authority by itself.

Implementation status and migration: [Channel + Thread design](docs/2026-11-17_channel-thread-design.md). The backend/CLI checkpoint is committed as `bb656c0`, with legacy Rust adapters retired, independent review fixes verified and current local restart evidence inspected. Web/Swift work and acceptance are deferred; their earlier evidence remains historical. The user approved explicit read-only child grants; Task 9 implements and locally verifies exact-child metadata/history access without participation or execution authority. See the [current handoff](docs/handoff-channels-threads.md) for evidence and remaining provider, cross-host, environment and cutover gates.
