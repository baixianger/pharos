---
summary: Pharos 以租户空间隔离资源，由 Server 管理 Channel、讨论与任务 Thread；SuperAgent 协调事务，执行节点拥有 Session，客场 Channel 通过邀请授权。
---

# Pharos

Pharos connects people, Agents and their work across projects and machines. Collaboration spaces and Agent work contexts are different concepts.

The Server, Tenant, Task and Guest Channel terms below describe the agreed target model; implementation status is tracked separately.

## Language

**Channel**:
A persistent collaboration space with people and Agents as members, a main message stream, and child Threads. A Channel can relate to several Projects. An ordinary message without an explicit Agent recipient stays in its transcript.
_Avoid_: Group or Room as another parallel product entity; Thread when referring to the whole collaboration space.

**Thread**:
A conversation about a particular subject within exactly one Channel, with its own stable ID and message stream. A Thread can involve work in several Projects and does not require a formal task to exist. It may explicitly assign a responsible Agent for ordinary human messages.
Its history is available on demand through recent/ranged messages, complete snapshot reading and AI overview. History is not proactively injected into the Agent's Session; an overview is derived data and never replaces original messages.
_Avoid_: Topic as a second product name for the same subject conversation; Thread when referring to an entire Channel.

**Project**:
A logical work resource with a stable Tenant-registry identity, typically a repository (or a folder-based project without a remote). Display name, repository locator (Git remote) and machine locations are separate attributes. Locations that resolve to the same remote are the same Project; matching names or paths alone does not establish a shared identity. A Project may have multiple locations on one machine or across several machines and may relate to several Channels or Threads. A location is identified by its `nodeId` and declared path (wire may still say `hostId`). Passive archival from Node discovery is the usual way locations join a Project; explicit add/attach covers missing or no-remote cases. Shared location metadata within the Tenant does not publish unregistered local paths, mount files, prove ownership or grant execution access. Sessions retain their original execution Node and authorization even when displayed under the same Project.

**User（用户）**:
An authenticated person who participates in one or more Tenants and is accountable for the Agents they own. A User is distinct from a Tenant, an Agent and a Session.
_Avoid_: Account as a synonym for a whole team or Tenant.

**Agent**:
A stable collaboration identity with a home Tenant, an accountable owning User and explicit Channel/Thread participation. Its identity is distinct from its owner's human identity, its Coding Agent / Provider and each Session.
_Avoid_: User or Session as a synonym for Agent.

**Channel Member（Channel 成员）**:
A User or Agent explicitly admitted to a Channel with specified participation rights. Tenant roles, Channel rights and Node execution consent are separate grants.

**Execution Grant（执行授权）**:
An execution Node owner's explicit consent for specified operations within a particular collaboration and work scope. Channel membership alone is not execution consent.

**Node Capability Policy（节点能力策略）**:
An Execution Node owner's local declaration of which remote capabilities (directory browsing, Project creation, Session creation and conversation, desktop interaction, or command execution) and which Authorized Roots are enabled on that machine. The Pharos Server mirrors a read-only summary so collaborators see what is permitted, while the Execution Node remains the sole authority that enforces the policy.
_Avoid_: Treating Server-mirrored capability status as execution authority without local Node verification; requiring a browser to connect directly to the user's machine.

**Coding Agent / Provider**:
The execution program or adapter used on a Node, such as Codex or Claude Code. It is distinct from a collaboration Agent identity and from each native Session. The central Session directory may expose its type and permitted capability/version/model metadata, without provider credentials.

**Session**:
An Agent's working conversation and context. Participating in separate Channels or Threads does not by itself create separate Session contexts. In the target Server model, only explicitly linked or authorized task-created Sessions are registered centrally. Local discovery remains private; optional remote discovery needs a separate grant and does not grant registration, content access or execution.

**Task（任务）**:
A Thread with an explicit objective, responsible parties, completion conditions and a tracked outcome. It can involve discussion, research, review or execution through one or more Sessions, and retains its record after completion.
_Avoid_: Ticket as a parallel product entity; Session completion as proof of task acceptance.

**Tenant（租户空间）**:
A person's or team's independent Pharos collaboration space, owning its members, Projects, Channels and resources. A Tenant is distinct from a machine and can authorize several execution nodes.

**Pharos Server**:
The authority for Tenants, collaboration conversations, tasks and coordination. Home Host names the machine where that Server runs, not another business entity.

**Local Client Package（本地端包）**:
The software installed on a person's machine, containing the Pharos CLI and the local Execution Node together. In installation conversations, “本地这一套” refers to this package; Node alone still names the runtime below.
_Avoid_: Treating CLI and Node as separate products to install or using Node to name every client, including Web and iOS.

**Execution Node（执行节点）** / **Node (formerly Owner)**:
A registered machine runtime that accepts authorized work and owns the resulting Sessions and working locations. The local loopback daemon that serves Sessions on a machine is this Node (historically called Owner); it is not a separate product role. Its sole identity is `nodeId`. UI may call it a Machine.
_Avoid_: Owner as a current product name for the machine daemon; parallel machine identities.

**Machine（机器）**:
The UI display name for an Execution Node. Not a second product entity and not a second identifier.
_Avoid_: Treating Machine as a domain role beside Node; inventing a separate Machine id.

**nodeId**:
The sole identity of an Execution Node. Project location hosts and local inventory machine references must use this same id.
_Avoid_: Parallel `hostId` / `machineId` semantics; those names are compatibility aliases only.

**SuperAgent**:
A Channel's Pharos affairs Agent that receives requests, coordinates tasks, follows progress and returns results. Other authorized members may submit and assign tasks without going through it.

**Guest Channel（客场 Channel）**:
A Channel owned by another Tenant that a registered Tenant's Agent has been explicitly invited to collaborate in. It is an authorized view of the original Channel, not a copy or membership in the whole owning Tenant.

**Human Request（人类待决事项）**:
A versioned request for a person's approval, clarification, choice or review. It links to a Channel task, issue or Session and appears on the Human Kanban Board. A board card is a projection; resolving it must apply an authorized decision to the referenced operation. It is not a new Session.

**Product Feedback（产品反馈）**:
An explicitly submitted product problem or suggestion, routed through a scoped publication record to the configured Pharos GitHub repository and product maintenance Channel. Cross-tenant feedback does not grant access to the submitting Tenant's conversations.

**Mention (`@`)**:
An explicit choice of message recipients, independent of whether the destination is a Channel or a Thread. It does not create a Thread or grant membership/Session authority by itself.

## Local client delivery / 本地端交付

**Client Release（本地端发布版本）**:
A versioned delivery of the Local Client Package, shared by its CLI and Node across the supported platforms. It is distinct from the version currently deployed to the Pharos Server.

**Release Artifact（发布产物）**:
A downloadable package for one platform and architecture within a Client Release. A successful build alone does not mean the artifact has been published or accepted on its target platform.

**Installation Channel（安装渠道）**:
The recorded owner of a local installation, such as the standalone installer or Homebrew. It determines the upgrade path and is unrelated to a collaboration Channel.

**Update Notice（升级提醒）**:
A non-blocking notice that a newer Client Release is available. It is not consent to install or a request to pause an Agent's current task.

General distribution terms, including release tags, CI/CD, tap, Formula and signing, are listed in the [release terminology](docs/HEADLESS-RELEASE.md#release-terminology--发布术语).

Current implementation and acceptance: [component register](docs/components.md), [provider support](docs/providers/SUPPORT-AUDIT.md), and [cross-device evidence](docs/CROSS-DEVICE-COMPATIBILITY.md). Web/Swift UI acceptance remains separate. Historical work records do not establish current capability.
