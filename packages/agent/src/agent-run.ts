/**
 * 一键运行：createAgent + run 的快捷封装（Agent 实现侧的便捷入口）。
 */

import type {
    AgentDependencies,
    AgentInput,
    AgentParadigm,
    AgentSpec,
} from "@agent-one/core";
import { createAgent } from "./agent-maker.ts";

export interface RunAgentOptions {
    input: AgentInput;
    paradigm?: AgentParadigm;
}

export async function runAgent(
    spec: AgentSpec,
    deps: AgentDependencies,
    options: RunAgentOptions,
): Promise<void> {
    const agent = await createAgent(spec, deps, {
        input: options.input,
        ...(options.paradigm ? { paradigm: options.paradigm } : {}),
    });
    try {
        return await agent.run();
    } finally {
        await agent.dispose();
    }
}
