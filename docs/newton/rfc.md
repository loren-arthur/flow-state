# RFC: Verifiable System Representation and Walkthrough

**Status**: Draft
**Date**: March 2026

---

## Problem Statement

Software systems have outgrown the tools we use to understand them. A developer joining a large codebase, an LLM agent tasked with implementing a feature, or a team reviewing what an agent actually built — all face the same core problem: the system exists, but there is no faithful, navigable representation of what it does that connects intent to implementation.

Current approaches fail in two directions. Static documentation drifts from reality. Code-level tools (grep, IDEs, call graphs) require the reader to hold the system in their head and construct understanding from raw material. Neither approach scales to multi-service systems, and neither gives an LLM agent a reliable foundation for generating or verifying code.

This RFC describes a system for building, maintaining, and exploring a verifiable representation of software systems — one that accurately reflects what a system does, supports human understanding through guided traversal, and provides LLM agents the structured context they need to implement and verify changes.

---

## Use Cases

The system supports two primary flows and a natural combination of both.

### Code → Representation → Human

Given an existing system — a single service, a distributed application, or a company-wide architecture — the system extracts a faithful representation of what the code does. A human can then explore that representation through a conversational interface, traversing flows, asking questions about behavior, and building deep understanding of the system without reading raw code.

This use case is the foundation for onboarding, for code review of LLM-generated systems, and for identifying gaps between what was designed and what was built.

### Human → Representation → LLM Agent → Code

Starting from intent rather than code, a human describes a system through conversation. The representation is built collaboratively as the conversation develops. Once the representation is agreed upon, it becomes the specification that drives an LLM agent's implementation. The agent works from a precise, structured description of what to build rather than an ambiguous natural language prompt.

### The Hybrid: Code → Representation → Human → New Representation → LLM Agent → Code

The most complete workflow. An existing system is represented faithfully. A human explores the representation to build understanding, then extends or modifies it to describe new desired behavior. The delta between the original and new representation becomes the agent's work order. The agent implements the delta; the system verifies that the actual implementation now matches what was proposed.

---

## The Two-Layer Representation

A system representation consists of two distinct but linked layers. Neither is sufficient alone.

### Data Layer

The data layer describes entities, their states, the transitions between states, the guards that govern those transitions, and the invariants that must hold across all states. This is formally expressible as I/O Automata specifications — the same format Temper uses at runtime.

The data layer answers: **what data exists in the system, what forms can it take, and how does it move between those forms?**

Each entity is modeled as a state machine. States carry typed data shapes. Transitions are guarded actions with defined preconditions and effects. Invariants are properties that must hold regardless of which path through the state machine was taken.

The data layer is language-agnostic and formally verifiable. The Temper runtime can execute transitions against the data layer spec and produce expected outputs, making it the oracle for system verification.

### System Layer

The system layer describes the structure of the system that implements the data layer: what services exist, how they interact, what the code looks like at each point, how to observe system state at runtime, and where in the code each data transition actually occurs.

The system layer answers: **where does the data live, where does it change, and how can we observe it?**

Nodes in the system layer carry: the code that implements a transition, the runtime probes that can verify state (API endpoints, database queries, event stream observations), the service or component responsible for that behavior, and the data shape present at that node. Edges carry the flows between nodes — the paths data takes as it moves through the system.

### The Link Between Layers

The system layer is annotated with the data layer. Each node or transition in the system layer is bound to the corresponding entity action or state in the data layer. This binding is what makes the system's structure verifiable: a Temper runtime action corresponds to an observable system state, and the system layer describes exactly how to observe it.

---

## The Graph Model

The representation is a hierarchical graph of subgraphs. The graph is not held entirely in memory — subgraphs are loaded as a human or agent traverses into them.

### Hierarchy

The graph has clear abstraction layers. At the top, nodes represent the states a user encounters — what they see before and after an interaction. Descending through the hierarchy: services, components, entities, and ultimately individual functions. Each layer is a complete, coherent view of the system at that granularity.

The abstraction layers are not arbitrary. Each layer maps to a natural unit of understanding: user journeys at the top, implementation details at the bottom. A human can traverse from "what happens when a user checks out" down to "which function writes the reservation record" without losing the thread of understanding that connects them.

### Nodes

Every node represents a state. A state has:
- A data shape: the typed fields present in this state, including which service owns each field, which transitions created it, and which services can read or mutate it
- Observable probes: how to verify at runtime that the system is in this state
- Implementation references: the code that produces or maintains this state

Data provenance is tracked at the field level. For a given field in a given state, the graph records where it was created, which transitions can mutate it, which services have read access, and where it is persisted. This level of detail makes concurrency and race conditions visible: two parallel branches that both attempt to write the same field are identified as a conflict in the graph.

### Flows and Parallel Branching

Edges represent flows between nodes. A flow is triggered by an action — a user interaction, an internal system event, or an integration call — and carries data from one state to another.

Flows branch in parallel. When a user action triggers multiple concurrent operations — an inventory reservation, a payment authorization, and a notification dispatch all beginning simultaneously — each branch is represented as a separate path in the graph leading to its own node. Data can flow between parallel branches, and the graph tracks cross-branch data dependencies. This is the primary surface for understanding concurrency behavior: following data through parallel branches reveals where race conditions can occur, what ordering assumptions exist, and what the system's consistency model is.

---

## Actual and Proposed Representations

Two versions of the representation are maintained at all times.

### Actual

The actual representation is a faithful description of what the existing system does. It is derived from the codebase and must not misrepresent the system's behavior. Where the extraction process cannot determine behavior with confidence, nodes are marked as low-confidence and surfaced explicitly to the user. The actual representation is not modified during design conversations — it is updated only when the underlying system changes.

### Proposed

The proposed representation describes an agreed-upon future state of the system. It is built collaboratively between a human and an LLM agent during a design session. The human initiates this mode explicitly. During a design session, the agent can modify the proposed representation in response to the conversation; the actual representation remains unchanged.

### The Delta

The difference between actual and proposed is the system's work order for change. It describes what entities and states need to be added or modified in the data layer, what services and code paths need to change in the system layer, and what the new observable probes will be for the changed behavior.

The delta is expressed in terms both layers understand — IOA spec changes for the data layer, system map changes for the system layer — alongside the verification expectations that confirm the change was implemented correctly.

---

## Verification

The Temper runtime serves as the oracle for system verification. Because the data layer is an IOA specification, the runtime can evaluate any transition and produce the exact expected state that should result. This makes verification precise: for every action in a flow, there is a deterministic expected output.

The verification artifact is an enumerated list of flows. Each flow contains a sequence of actions, the expected system state after each action, and the runtime probes from the system layer that can be used to observe actual system state. An LLM agent or a human QA process can execute this list against the running system and confirm that actual behavior matches expected behavior.

When a coding agent implements a delta, the verification list derived from the proposed representation becomes the acceptance criteria. The agent's implementation is accepted when the actual representation extracted after the change matches the proposed representation, and the verification flows all pass.

---

## The Interaction Model

The primary interface is a chat conversation. A human explores the system by asking questions; the agent traverses the graph, loads subgraphs as needed, and responds with answers grounded in the representation. The agent can render diagrams of graph structure, print code snippets from implementation references, and show data shapes at any node.

The agent is not merely a query interface. During exploration of an existing system, it can ask clarifying questions that identify gaps or ambiguities in the representation. During design, it can ask questions that sharpen the proposed representation — identifying missing states, unconstrained transitions, or invariants the human has implied but not stated.

The conversation is aware of which mode it is in. During exploration of an existing system, the agent's representation is read-only. During a design session, initiated explicitly by the human, the agent writes to the proposed representation. The two modes do not mix within a session without explicit transition.

---

## Open Design Areas

The following areas are identified as requiring further design work, not resolved by this RFC:

**Extraction fidelity for existing codebases**: The process by which an existing codebase is converted into a two-layer representation involves decisions about confidence thresholds, what constitutes a low-confidence extraction, and how human annotation fits into the pipeline. These are implementation questions.

**Coding agent context format**: The optimal way to present the delta and verification list to a coding agent — balancing completeness against context efficiency — will require iteration. The structure of the handoff is an implementation detail.

**Graph persistence and synchronization**: How the actual representation is stored, updated when code changes, and kept in sync with a live system is an infrastructure question outside the scope of this RFC.

**Cross-entity and cross-service invariants**: The data layer today models per-entity state machines. Invariants that span multiple entities or services — "payment must be captured before inventory is committed" — are expressed in the system layer's flow annotations. The formal treatment of cross-layer invariants is an area for further design.

**Tooling for low-confidence extraction**: The presentation of low-confidence nodes to users, and the workflow for humans to resolve them (confirm, correct, or annotate), needs design work.
