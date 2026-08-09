/**
 * Agent 实现：createAgent 是唯一的创建入口（core 只定义契约，不定义工厂）。
 *
 * 用法：
 *   const agent = await createAgent(spec, deps);                    // 默认 ReAct
 *   const agent = await createAgent(spec, deps, { paradigm: prethinkPlanExecuteParadigm });
 *   const result = await agent.run();                               // 无参数启动
 *
 * 能力：
 *   - clone()：干净上下文 + 共享 provider / tools / memory，独立执行
 *   - cloneWithContext()：复制当前上下文快照
 *   - updateProvider()：更换 LLM 客户端（引擎按需读取 deps.provider）
 *   - updateEngine()：更换范式引擎
 */

import type {
    Agent,
    AgentContext,
    AgentDependencies,
    AgentEngine,
    AgentInput,
    AgentMemory,
    AgentMessage,
    AgentParadigm,
    AgentSpec,
    LLMClient,
} from "@agent-one/core";
import { createContext } from "./context-manager.ts";
import { defaultParadigm } from "./engines/index.ts";
import { randomId } from "./engines/shared.ts";

export interface AgentCreateOptions {
    /** 创建时注入的输入（写入上下文；run() 无参数直接执行）。 */
    input?: AgentInput;
    /** 范式；缺省使用 defaultParadigm（ReAct）。 */
    paradigm?: AgentParadigm;
}

/** 创建 Agent：spec（声明式）+ deps（注入的运行时组件）+ 可选 input / paradigm。 */
export async function createAgent(
    spec: AgentSpec,
    deps: AgentDependencies,
    options?: AgentCreateOptions,
): Promise<Agent> {
    const paradigm = options?.paradigm ?? defaultParadigm;
    if (options?.input) {
        deps.context.append(toUserMessage(options.input));
    }
    return new AgentImpl(spec, deps, paradigm);
}

function toUserMessage(input: AgentInput): AgentMessage {
    return {
        id: randomId(),
        role: "user",
        content: [{ type: "text", text: input.text }],
        createdAt: Date.now(),
    };
}

class AgentImpl implements Agent {
    readonly id: string;
    readonly spec: AgentSpec;
    provider: LLMClient;
    readonly context: AgentContext;
    readonly memory: AgentMemory;
    engine: AgentEngine;
    private readonly deps: AgentDependencies;
    private readonly paradigm: AgentParadigm;

    constructor(
        spec: AgentSpec,
        deps: AgentDependencies,
        paradigm: AgentParadigm,
    ) {
        this.deps = deps;
        this.paradigm = paradigm;
        this.id = spec.id ?? randomId();
        this.spec = spec;
        this.provider = deps.provider;
        this.context = deps.context;
        this.memory = deps.memory;
        this.engine = paradigm.create(spec, deps);
    }

    async run(): Promise<void> {
        while (!this.engine.done) {
            await this.engine.next();
            if (this.deps.signal?.aborted) {
                break;
            }
        }
    }

    clone(): Agent {
        return new AgentImpl(
            this.spec,
            { ...this.deps, context: createContext(this.context.sessionId) },
            this.paradigm,
        );
    }

    cloneWithContext(): Agent {
        const snapshot = this.context.snapshot();
        const context = createContext(this.context.sessionId);
        context.restore(snapshot);
        return new AgentImpl(this.spec, { ...this.deps, context }, this.paradigm);
    }

    updateProvider(provider: LLMClient): void {
        this.deps.provider = provider;
        this.provider = provider;
    }

    updateEngine(engine: AgentEngine): void {
        this.engine = engine;
    }

    async dispose(): Promise<void> {
        // 当前实现无外部资源；provider / engine 连接由各自实现负责。
    }
}
