// sh2-js-backends-cuda.mjs — JS transposition of the CUDA backend.
//
// The CUDA backend (sh2perl/backends/js/src/cuda_backend.rs) renders CUDA
// compute kernels; it has no JS-shaped runtime helper set. This module
// exists so the backend is represented in the js-backends inventory.

export const cudaRuntime = Object.create(null);

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('cuda backend transposition: no runtime helpers');
}
