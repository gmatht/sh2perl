// sh2-js-backends-glsl.mjs — JS transposition of the GLSL backend runtime
// helpers (scratch string materialization). Mirrors the minimal-helper
// pattern of sh2-js-backends-slice.mjs.

const SCRATCH_CAP = 4096;
const __glsl_scratch = new Array(SCRATCH_CAP);

export function glslScratchCap() { return SCRATCH_CAP; }
export function glslScratchGet(i) { return __glsl_scratch[i]; }
export function glslScratchSet(i, v) { __glsl_scratch[i] = v; }

export const glslRuntime = { SCRATCH_CAP, glslScratchGet, glslScratchSet };

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('glsl backend transposition loaded');
}
