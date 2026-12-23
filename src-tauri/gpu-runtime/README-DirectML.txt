The Windows x64 installer includes Microsoft.ML.OnnxRuntime.DirectML 1.24.4
and Microsoft.AI.DirectML 1.15.4. The build downloads both signed NuGet
packages and verifies pinned SHA-256 digests before extracting the runtime
and license files. No neural model is bundled.

Choose an installed model in Vision Models and run Select Subject twice.
A DirectML session means the provider registered and inference completed.
It does not guarantee every operator ran on the GPU. Use Windows Task
Manager's GPU compute graphs to inspect hardware use. Choose built-in
saliency for an offline CPU control run. If a neural session fails, the
result status identifies the CPU fallback.
