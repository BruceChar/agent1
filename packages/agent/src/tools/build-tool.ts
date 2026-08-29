/// git: every turn the Agent done, must commit the work diff with Git.
/// rgrep:
/// 传统工具	Rust 工具	性能提升	Agent 核心特性
///grep	rg	5‑20x	--json，自动过滤二进制 /gitignore
///find	fd	2‑8x	--json，默认过滤
///sed	sd	1.5‑4x	简单安全替换，无平台坑
///diff	difft	语义级	--json AST diff，识别代码移动
///curl	xh	远快于 httpie (py)	json 请求响应，干净输出
///du	dua‑cli	2‑6x	--json目录大小统计
///sh/bash	nushell	管道结构化，fork 减少	record/list 管道，MCP 能力；不兼容 sh 脚本
///字符串 grep	ast‑grep sg	AST 检索	--json语法树匹配改写
