# 编写组合工具
需要复用多次只读调用时，在 .agents/tools/ptc_<slug>.json 编写 v1 声明式程序。每个 steps 项只调用已注册且当前任务获准的工具，用 bind 命名结果；result 选择一个已绑定值。先对照运行时列出的工具和输入，不创造不存在的工具。示例：
{"version":1,"name":"ptc_project_brief","description":"读取研究基本信息","inputs":[],"steps":[{"bind":"project","call":"get_study_project","args":{}}],"result":{"ref":"project","pointer":""}}
使用只读样本测试输入、输出与拒绝路径。保存清单不授予文件、命令或网络权限；不要将凭据写进清单。

所有者可用 litshop study ptc-list 查看候选，通过 ptc-enable 将精确摘要绑定到本研究和指定配置，ptc-disable 可撤销。只展示待审内容，不代替所有者批准。
