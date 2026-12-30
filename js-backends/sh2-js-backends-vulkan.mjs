// sh2-js-backends-vulkan.mjs — JS transposition of the Vulkan backend.
//
// The Vulkan backend (sh2perl/backends/js/src/vulkan_backend.rs) renders
// Vulkan compute kernels; it has no JS-shaped runtime helper set.

export const vulkanRuntime = Object.create(null);

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('vulkan backend transposition: no runtime helpers');
}
