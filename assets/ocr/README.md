# 离线识别用的模型与运行库

「登记新员工 › 识别入职表」用到的文件。它们由 `crates/hr-app/src/ocr/runtime.rs` 编进程序，
运行时不联网、不需要另外安装任何东西；发版仍然是一个 exe。

| 文件 | 来源 | 大小（字节） | SHA-256 | 许可 |
| --- | --- | --- | --- | --- |
| `ch_PP-OCRv5_det_mobile.onnx` | ModelScope 仓库 `RapidAI/RapidOCR` 的 `onnx/PP-OCRv5/det/` | 4,819,576 | `4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae` | Apache-2.0 |
| `ch_PP-OCRv5_rec_mobile.onnx` | 同上，`onnx/PP-OCRv5/rec/` | 16,631,306 | `5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5` | Apache-2.0 |
| `onnxruntime.dll`（1.22.1，win-x64） | GitHub `microsoft/onnxruntime` 发布包 `onnxruntime-win-x64-1.22.1.zip` 里的 `lib/onnxruntime.dll` | 12,416,032 | `7788f3f38e9a339003f7d7e1bf47f928287cf409bb5273273149e1282fbf503f` | MIT |

同仓库还有一个方向分类模型（`onnx/PP-OCRv5/cls/`，判断一行字是不是倒着印的），**没有用**：`paddle-ocr-rs`
按旧版方向模型写死了 48×192 的输入尺寸，和它对不上。表放倒了的情况由识别流程自己处理
（认不出栏目时把整张图转 90° / 180° / 270° 各试一次）。

下载地址（2026-12-20 核对可用）：

- 模型：`https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/master/onnx/PP-OCRv5/{det,rec}/<文件名>`
- 运行库：`https://github.com/microsoft/onnxruntime/releases/download/v1.22.1/onnxruntime-win-x64-1.22.1.zip`

许可说明：

- 模型是飞桨 PaddleOCR 的 PP-OCRv5（mobile 版），Apache-2.0 许可，全文见 `LICENSE-PP-OCR.txt`。
- `onnxruntime.dll` 是微软的 ONNX Runtime 1.22.1，MIT 许可，带微软数字签名；许可、第三方声明和隐私说明
  见 `onnxruntime-LICENSE.txt`、`onnxruntime-ThirdPartyNotices.txt`、`onnxruntime-Privacy.md`。程序加载它时
  关闭了它的遥测（`ort::init_from(..).with_telemetry(false)`），不会向微软发送任何事件。

运行库的版本要和 `ort` crate 锁定的版本配套（现在是 `ort =2.0.0-rc.10` 配 1.22.1）。升级 `ort` 时要同时
换这里的 dll，并重跑 `cargo test -p hr-app ocr`。
