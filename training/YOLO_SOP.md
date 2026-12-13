# V2 YOLO 训练与模型验收

## 当前是否值得训练

先运行以下只读检查。训练准备只依赖 Python 3.10+ 标准库。基线命令另需 Rust 工具链、V2 锁定依赖及仓库的 ONNX Runtime，报告写入 training/out/baseline.json。

```powershell
python -m unittest discover -s training/tests
python training/prepare_dataset.py --dry-run
python training/model_gate.py --baseline
```

以实际清单为准。原始 520/63 张中，历史完全重复或同批次的 39 张不参加验证，余下 8 张困难样本归入训练，当前可用 528/16。保留原始目录，禁止绕过清单直接对原始 data.yaml 训练。类别 6、7、8 仍缺正样本，当前仅允许诊断和补数据。缺失任一类时打包、训练和上架都会停止。

## 补样与隔离

- 在设置中按需开启“收集可疑帧”。默认关闭。持续未知页、跨页循环、循环恢复、主菜单检测与判页冲突、已有异常或 OCR 漏读均可触发。新触发使用新鲜证据，沿用每日配额和节流。data/diagnostics/unpaired-sampling 约 256 MiB 后停止新增，保留旧文件。没有自动上传。
- 新触发的元数据记录原因、最近页面和最多 12 个归一化左上角 xywh 框及分数。画面来自诊断缓存，不能假定框与截图完全同步。检查隐私后按 [标注规范](labeling_guide.md) 人工标注，不能直接用于训练。空标签仅限九类目标全部不存在。
- 用 batch-采集编号__帧名.png 和同名 txt，编号使用小写字母、数字或连字符。同一场次、同源相邻帧及增强版本共用编号。训练和验证分开采集，优先补空槽、升序、降序、积分栏和真主菜单。不要将独立验收帧放进 negatives、训练集或调参集。
- 另建 training/benchmark/images 与 training/benchmark/labels，本地默认忽略。覆盖九类和非主菜单场景，包含不同分辨率、物品滚动、弹窗、周活动。验收图与训练、验证、历史排除图、困难样本按 SHA-256 和批次隔离。64 位 dHash 距离不超过 1 的跨集合图会写入告警供人工抽检，静态 UI 可能产生误报；完全重复或同批次图硬拦截。没有来源记录的旧图无法证明绝对独立。
- negatives 是历史回归集合，含真主菜单，按标签判定。该集合与训练数据重叠，不用于声称独立准确率。

## 训练与上架

补齐后才运行以下命令。使用相同依赖版本和数据集指纹。训练环境安装 ultralytics、onnx、onnxruntime、numpy、pillow。云端仅使用通过检查的 dataset.zip，禁用 HUB 托管。外部候选一律回到本地检查。禁止把验收图上传作为训练样本。

```powershell
python training/prepare_dataset.py --pack
python training/train_yolo.py --epochs 100 --imgsz 640 --batch 16 --seed 0 --deterministic
python training/scrub_onnx.py training/out/yolo26n_candidate.onnx --check
python training/model_gate.py
```

手动导出先运行 scrub_onnx.py 去掉 --check 清洗元数据。内部 FP16 权重可用，V2 输入输出必须 FP32。导出不兼容时使用 --fp32。保留九类顺序与模型 names。正式门禁使用发布默认阈值，额外诊断可传 --score、--classify 和 --nms。

门禁用 Rust 实际检测器比较两版 CPU 框，以 IoU 0.5 一对一匹配。比较部署阈值下每类 AP50:95、命中和多余框，不等同于训练框架的全阈值 mAP。主菜单误报和漏报须为零，独立集前六类召回至少 99%，且任何启用的独立验收类别有真值却零命中时直接判定失败；当前放行容差为 CPU P95 增幅 ≤15%、AP 降幅 ≤0.03、非主菜单多余框 ≤+2 且 TP 不下降，同时在 gate.json 保留严格对照（strict_comparison：P95 +5%、AP/FP 零退化）供审阅。每帧预热一次再测一次，机器繁忙时需空闲复测。候选还需 DirectML 真后端验证，回退 CPU 不算通过；`--allow-cpu-only` 仅用于无 DirectML 环境诊断，绝不代表真后端通过，且 `--promote` 始终强制重验 DirectML。小样本通过不能证明线上准确率。报告见 training/out/gate.json。

仅在人工复核且获准替换后执行 python training/train_yolo.py --promote。它重新运行门禁，按正式模型 SHA-256 备份到 training/out，再原子替换。上架后须通过以下检查及游戏实测再发布。失败时停止发布，校验备份与文件名中的哈希一致后恢复原模型并重跑检查。

```powershell
./tools/run_v2_replay_gate.ps1
cargo test --locked --manifest-path v2/Cargo.toml -p v2-bot --lib --tests
cargo test --locked --manifest-path v2/Cargo.toml -p efootball-bot --bin efootball-bot
```
