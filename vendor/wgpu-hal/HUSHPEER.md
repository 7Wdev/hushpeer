# Hushpeer patch to `wgpu-hal` 30.0.2

Copied from crates.io `wgpu-hal` 30.0.2 (checksum
`a57452fe453658e141aafdb09de1028afa498805fab518238ddf372a518813ff`) and wired in through
`[patch.crates-io]` in the workspace `Cargo.toml`. Approved by the owner on 2026-12-12 ("Yes,
add the patch", issue #1). Every file is the published crate's, apart from the two hunks below
(the crate's `.cargo-ok` marker is left out). Each hunk is marked `Hushpeer patch`.

## The bug

On Imagination's proprietary Vulkan driver (PowerVR Rogue: GE8320, GE8322, IMG8322 and the
newer parts in the Pixel 10), `wgpu-hal` 30.0.2 chains a `VkTimelineSemaphoreSubmitInfo` whose
value counts are smaller than the semaphore counts. The driver reads a value for every semaphore
anyway, reads past the array, and the process dies with a SIGSEGV inside `vkQueueSubmit`. A
signal is not a Rust panic, so nothing in the app can catch it. Both users of `wgpu` here are
affected: `hp-mint-gpu` and the UI (`gpui-pre-wgpu`, which renders through `wgpu` on Vulkan on
Android).

## The change

Both hunks are upstream's, unchanged in effect:

1. `src/vulkan/semaphore_list.rs`, `add_to_submit`: when either list carries timeline values,
   pad both lists with dummy values so every semaphore has one. Vulkan ignores the values of
   binary semaphores. Upstream: gfx-rs/wgpu#10677 (in wgpu-hal 31.0.x).
2. `src/vulkan/adapter.rs`: timeline semaphores are off on `IMAGINATION_PROPRIETARY`, so that
   driver takes the fence path. Upstream: gfx-rs/wgpu#10992 (in wgpu-hal 31.0.x). A driver too
   old to report a driver id keeps timeline semaphores; hunk 1 still covers it.

GPU plumbing only: no change to postage, stamps or any check. The cost is the fence path on
Imagination's driver, as upstream chose.

## When to remove it

When the workspace moves to `wgpu` >= 31 (today `gpui-pre-wgpu` 0.3.14 and 0.3.16 both need
`wgpu` ^30): delete `vendor/wgpu-hal` and its `[patch.crates-io]` line.

## The diff against 30.0.2

```diff
--- a/src/vulkan/adapter.rs
+++ b/src/vulkan/adapter.rs
@@ -2393,7 +2393,11 @@
         let private_caps = super::PrivateCapabilities {
             image_view_usage: phd_capabilities.device_api_version >= vk::API_VERSION_1_1
                 || phd_capabilities.supports_extension(khr::maintenance2::NAME),
-            timeline_semaphores: match phd_features.timeline_semaphore {
+            // Hushpeer patch (gfx-rs/wgpu#10992, backported from wgpu-hal 31.0.1; remove when
+            // wgpu >= 31): Imagination's proprietary driver advertises timeline semaphores
+            // that can't be relied on, so it gets the fence path.
+            timeline_semaphores: !phd_capabilities.is_driver(vk::DriverId::IMAGINATION_PROPRIETARY)
+                && match phd_features.timeline_semaphore {
                 Some(features) => features.timeline_semaphore == vk::TRUE,
                 None => phd_features
                     .timeline_semaphore
--- a/src/vulkan/semaphore_list.rs
+++ b/src/vulkan/semaphore_list.rs
@@ -88,6 +88,16 @@
 
         let timeline_info = timeline_info.write(vk::TimelineSemaphoreSubmitInfo::default());
 
+        // Hushpeer patch (gfx-rs/wgpu#10677, backported from wgpu-hal 31.0.1; remove when
+        // wgpu >= 31): some drivers read a value for every semaphore when the timeline info
+        // is chained, and ignore the value counts. Seen on Imagination's proprietary driver
+        // (Pixel 10, Moto G54, Teclast P50AI) and on the Android 16 emulator (gfxstream).
+        // Vulkan ignores the values of binary semaphores.
+        if !wait_semaphores.values.is_empty() || !signal_semaphores.values.is_empty() {
+            wait_semaphores.pad_values();
+            signal_semaphores.pad_values();
+        }
+
         let mut uses_timeline = false;
 
         if !wait_semaphores.values.is_empty() {
```
