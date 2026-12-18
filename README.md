# EVE Corp · 本地 JSON 版

本分支保存使用 JSON 数据目录的 Windows 本地客户端。main 分支使用 SQLite，两个版本请勿同时启动。默认人员和建制为空，现有本机文件不会被重置。

## 启动

运行 cargo build --release --locked，然后启动 target/release/eve-corp-assets.exe。默认访问 http://localhost:18000/ 。配置保存在 %APPDATA% 下的 EveCorpAssets 目录，可通过 ECAS_DATA_DIR 指向独立目录。不要将真实凭据、授权缓存和军团数据提交到仓库。

## 脑插计算

- 选择套装、脑控学门槛和预算即可比较混装。默认填满六槽，可以允许空槽、手动锁定物品和替换单价。
- 蓝线保留同等价格下提升最高的方案。每亿提升、归一化曲线拐点和预算内最高提升可分别查看。只有同系列的有效强化项相乘。固定点数单独处理，感应强度需填写未装插基础值。仿生系列的周期叠加惩罚单独列出。
- 学习插平替按相同槽位、属性不低于目标、卖价严格更低筛选。区域卖价来自 Fuzzwork，可能分布在不同空间站。没有有效卖单就不参与。
- 套装数据来自 EVE Online Static Data Export。下载官方 JSONL ZIP 后运行 python tools/implants.py 文件路径 即可重建目录。规则可对照 https://wiki.eveuniversity.org/Implants 。
- 运行 cargo test --locked 和 node tests/implants.cjs 执行回归检查。
