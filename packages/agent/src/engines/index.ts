/**
 * agent 包内置范式引擎（满足 AgentEngine 协议的默认实现，依赖 @agent-one/core）。
 */

import type { AgentParadigm } from "@agent-one/core";

export * from "./codec.ts";
export * from "./react.ts";
export * from "./prethink-plan-execute.ts";

import { reactParadigm } from "./react.ts";

/** 默认范式：ReAct。Agent 包在未显式指定范式时使用它。 */
export const defaultParadigm: AgentParadigm = reactParadigm;
