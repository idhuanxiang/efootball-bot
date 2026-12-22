# 高清样本筛选与模型接入

在开发者页用「抓拍当前 1 帧（原图）」留存待标注画面，或用全流程采集保留同一帧的候选标注。采样图最宽 2560 像素。预览截图和反馈图用于排障，不能代替完整训练样本。

## 复核和训练条件

运行 `python training/dataset_split.py --readiness` 查看报告。自动化训练前使用 `--require-ready`，缺正样本时保留 JSON 并返回 2，解析错误返回 1。已有正式模型继续可用。

`review_reasons` 只依据元数据标记 OCR 难例、标注疑点和焦点未变化。后者需要提供 `navigation_result=no_change_seen` 或布尔字段 `unchanged_focus`。这些提示需要人工核验。近似去重按来源目录、用途与复核类型分组。导出清单须使用新文件名。

## 筛选

安装 Pillow 后，在仓库根目录用 PowerShell 运行。将路径换成本地采集目录，输出留在仓库外。

```powershell
$env:PYTHONUTF8 = '1'
python -B training/audit_captures.py "$env:LOCALAPPDATA/eFootball Bot/data/captures" --budget-mib 512 |
    Set-Content -Encoding utf8 "$env:TEMP/efootball-review.jsonl"
```

每张 PNG 一条记录。按字节摘要去重，按路径排序。预算只限制选中图片的总字节数，不删除源文件，不对采样目录执行清理。只在同一来源组内抽取相邻帧，按采集会话分组划分训练和验证集。若一次会话分散到多个目录，划分前手动合并分组。

| 字段 | 复核方式 |
| --- | --- |
| `quality` | `black`、`low_detail` 和 `thumbnail` 单独检查。低细节是边缘强度启发式，纯色背景上的小字也可能被标记。 |
| `review` / `check_labels` | 分别表示需人工复核和已有候选标注待核对。无标注或空文件不自动认定为困难负样本。 |
| `selected` | 表示在预算内且适合优先复核。核对 `duplicate_of`、`over_budget`，将复核结果交给现有入库流程。 |

## 导出和验收

保留正式包文件名 `models/yolo/yolo26n.onnx`。解码看张量形状。单个 FP32 输入为固定 `[1,3,H,W]`，宽高各 1–4096，建议 640。首个 FP32 输出为 `[1,13,N]` 或 `[1,N,13]`，端到端检测头为 `[1,6,N]` 或 `[1,N,6]`。六列为 xyxy、置信度和类别 ID。类别顺序见 [classes.txt](../src/EfootballBot/models/yolo/classes.txt)。接口通过不能证明标签语义、精度及后端兼容性。

- 先用 [prepare_dataset.py](prepare_dataset.py) 的 `--dry-run` 检查划分和正样本覆盖。补齐训练与验证两侧缺类后再重训。保留清洗、[结构检查](verify_model.py)和[模型上架检查](model_gate.py)。
- 用两版相同的真图运行 [compare_vision.ps1](../tools/compare_vision.ps1)。引擎重构要求框、文字和位置摘要一致。更换权重时单独比较分类召回、误检和耗时，不能套用旧权重逐位相同的条件。
- [回放门禁](../tools/run_v2_replay_gate.ps1)覆盖连续超时、重载后的新证据、联赛道具、活动导航和弹窗。Windows 反馈包的 `yolo_file_sha256_at_report` 代表报告生成时的配置目录文件，文件缺失或不可读时为空。运行中替换磁盘文件后，该值不能证明内存里已加载相同模型。
