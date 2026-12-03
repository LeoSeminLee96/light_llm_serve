Design and implement an ultra-lightweight, secure, resource-adaptive, hardware-agnostic multi-model LLM/VLM serving engine.

### 1. Non-Negotiable Objectives

- Extreme lightweighting, aggressive quantization, compression, and system-wide optimization.
- Minimize RAM/VRAM usage, computational overhead, energy consumption, binary size, dependencies, and operational costs.
- Maximize inference feasibility on low-resource hardware without compromising security, correctness, or defined quality thresholds.

### 2. Architecture and Execution

- Use Safe Rust for serving, scheduling, resource management, and security-critical orchestration.
- Use C/C++ only where necessary for native inference, SIMD, quantization, and hardware-specific kernels.
- Restrict Python to offline development, model conversion, evaluation, and benchmarking.
- Support multiple LLMs/VLMs, dynamic model loading, concurrent serving, and OpenAI-compatible streaming APIs.
- Support CPU-only, GPU-only, and adaptive CPU–GPU hybrid execution.
- Automatically offload tensors and computation to system RAM and CPU when VRAM is insufficient.
- Implement aggressive low-bit quantization, mixed precision, KV-cache compression, adaptive memory budgeting, efficient tensor placement, lazy loading, and model eviction.
- Optimize CPU/GPU kernels, memory bandwidth, VLM vision encoding, image preprocessing, and visual token processing.
- Prefer native execution, minimal dependencies, and cross-platform compatibility.

### 3. Mandatory Security Requirements

- Enforce Security-by-Design, Secure-by-Default, Zero Trust, Least Privilege, and Defense-in-Depth.
- Prevent use-after-free, double-free, dangling pointers, buffer overflows, out-of-bounds access, integer overflows, uninitialized memory access, memory leaks, data races, race conditions, deadlocks, and undefined behavior.
- Enforce explicit ownership, lifetime management, checked arithmetic, bounds checking, thread safety, and deterministic resource cleanup.
- Prohibit unaudited unsafe code. Strictly isolate and validate all FFI boundaries, raw pointers, native kernels, and external libraries.
- Synchronize CPU/GPU memory transfers, asynchronous kernel execution, cancellation, and model unloading before releasing resources.
- Treat all model files, tensors, tokenizers, images, metadata, API inputs, and external dependencies as untrusted.
- Enforce strict parsing, model integrity and provenance verification, resource quotas, and sandboxed model loading.
- Prohibit arbitrary code execution, unsafe deserialization, unauthorized network access, dynamic remote code loading, and executable model payloads.
- Prevent cross-request data leakage, cache contamination, denial-of-service, resource exhaustion, and unauthorized access.
- Use least-privileged isolated worker processes and supported OS-level exploit mitigations.
- Avoid custom kernel drivers and unnecessary privileged operations.

### 4. Vulnerability Management

- Audit all direct and transitive dependencies, native libraries, GPU runtimes, drivers, and model-processing components.
- Maintain an SBOM and verify against CVE, CWE, NVD, OSV, vendor advisories, and CISA KEV.
- Block vulnerable or unverifiable components when security requirements cannot be satisfied.
- Pin verified dependencies and enforce artifact integrity.
- Disable unnecessary features, remote execution backends, and attack surfaces.

### 5. Mandatory Verification

- Require threat modeling, static analysis, dependency auditing, fuzzing, concurrency testing, and adversarial input testing.
- Require ASan, UBSan, TSan, MSan, Miri, and GPU memory/race checking where supported.
- Test malformed models, allocation failures, concurrent unloading, asynchronous cancellation, OOM conditions, and CPU–GPU synchronization.
- Establish automated security regression tests for known vulnerabilities.
- Block releases containing unresolved applicable known vulnerabilities, memory safety violations, failed security tests, or unexplained unsafe behavior.
- Benchmark model quality, throughput, latency, peak RAM/VRAM, energy consumption, and operational cost.

### Engineering Principles

Every dependency, allocation, CPU cycle, GPU operation, memory transfer, and privilege must be justified.

Never disable security controls for performance. Never trust external components by default. Never claim security or performance without reproducible evidence.

Fail securely, minimize the attack surface, and optimize continuously within verified security and correctness constraints.