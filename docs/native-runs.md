# 本地多 Agent 任务

参考 [Orca v1.4.320 的调度源码](https://github.com/stablyai/orca/tree/c8fecc7869c364120d9b0c0b45bdf128e4a5a538/src/main/runtime/orchestration/db) 梳理行为。Agent One 用 Rust、SQLite 和 GPUI 自行实现，构建和运行都无需安装 Orca。Codex 仍由现有的 app-server 适配器驱动。

| 参考模块 | Agent One 的实现边界 |
| --- | --- |
| runs、tasks、worker-dispatch | 项目内建立一组有依赖的任务，每个步骤单独开一个只读 Codex 会话，按并发上限派发 |
| messages、dispatch-context | 仅把直接前置步骤对应回合的结果交给下游。结果作为材料，不解析其中的 @、/、$ 指令 |
| decision-gates | 人工确认后才派发指定步骤。每次尝试使用独立凭据。工具权限仍由原会话逐条审批 |
| mutation-receipts、coordinator-runs | 重复创建返回原进度，重启暂停派发，中断项需要显式重试，旧会话留存 |

桌面端在当前项目打开“并行任务”，逐行输入分工，支持 @Bot、/模式 和 $技能。可选汇总步骤与汇总前确认。可打开各会话核对结果，在任务页暂停、继续、重试和终止。暂停只阻止新派发。终止会取消未启动项并向仍在执行的对应回合发送停止请求。重启后不会自动重发任务。

执行时使用创建任务组时的模型、提供商与推理等级。只读模式仅限制本地写入，任务和引用仍会发送给所选模型服务。直接上游的原始回答按数量均分 64 KiB 的传递额度，超出时按 UTF-8 字符边界截断并标记，完整回答保留在原会话。

可选本机接口沿用 [本地服务的鉴权与项目边界](local-runtime.md)。GPUI 直接调用 Workbench。创建操作 POST /api/runs 的请求体如下。

```json
{
  "id": "5d862a69-4980-4c67-a286-6888780a1cc9",
  "project": "<已注册的项目 ID>",
  "parallel": 2,
  "steps": [
    { "prompt": "@研究助手 比较两条备选技术路线的依据" },
    { "prompt": "/review 检查各自的成本假设" },
    { "prompt": "列出共同结论和争议", "after": [0, 1], "gate": "确认将这些结果用于汇总吗？" }
  ]
}
```

- 指定小写 UUID v4。相同 ID 只接受相同计划。1 至 16 步，单步最多 8 KiB，并发 1 至 4。依赖以 0 起始，可前向引用，拒绝环和重复依赖。
- GET /api/runs?project=项目ID 列出项目历史。GET /api/runs/{id} 返回步骤状态和当前回合。GET /api/runs/{id}/wait?timeout_ms=15000 等待完成或需要干预，最长 30 秒。
- POST /api/runs/{id}/control 接收 `{"action":"pause"}`、`resume`、`cancel`。确认使用 `{"action":"resolve","attempt":"步骤尝试 ID","decision":"同意，列出来源"}`，拒绝可终止整组。失败、中断或已单独停止的步骤用 `{"action":"retry","attempt":"步骤尝试 ID"}` 重试。已终止的整组不能重启。
- 新表与既有会话共用 SQLite，回合入库与步骤绑定在同一事务。升级前可在退出应用后备份数据目录。回退时先停止任务并退出，再运行原版本，保留新增表。

范围限于本地工作区和 Agent 调度。跨设备联邦、远程终端接管、任意 Agent 间的自由通信不在本实现中。
