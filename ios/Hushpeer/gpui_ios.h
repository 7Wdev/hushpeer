#ifndef GPUI_IOS_H
#define GPUI_IOS_H

#include <stdint.h>
#include <stdbool.h>

#ifdef __cplusplus
extern "C" {
#endif

void* gpui_ios_initialize(void);
void gpui_ios_did_finish_launching(void* app_ptr);
void gpui_ios_will_enter_foreground(void* app_ptr);
void gpui_ios_did_become_active(void* app_ptr);
void gpui_ios_will_resign_active(void* app_ptr);
void gpui_ios_did_enter_background(void* app_ptr);
void gpui_ios_will_terminate(void* app_ptr);
void gpui_ios_handle_touch(void* window_ptr, void* touch_ptr, void* event_ptr);
bool gpui_ios_request_frame(void* window_ptr);
void* gpui_ios_get_window(void);
void gpui_ios_register_app(void);
void gpui_ios_run_demo(void);

#ifdef __cplusplus
}
#endif

#endif
