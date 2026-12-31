# 编写组合工具
Description: 编写可复用的组合工具，定义其输入、步骤和结果。

需要整合多次只读查询时，可在 .agents/tools/ptc_<slug>.json 写 v1 声明式组合。每个步骤调用一个已注册的函数，用 bind 命名结果；result 引用一个绑定值。先查看运行时的输入定义，不要虚构函数。示例：
{"version":1,"name":"ptc_project_brief","description":"读取研究基本信息","inputs":[],"steps":[{"bind":"project","call":"get_study_project","args":{}}],"result":{"ref":"project","pointer":""}}

用最小研究样本测试成功与输入缺失两条路径，核对结果后再扩大样本。
