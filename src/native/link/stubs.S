/* The two hooks' entry stubs. Each replaces one `bl` in hmi; it calls our C and
 * then tail-jumps to the function VW's `bl` called, with VW's registers and VW's return address (lr) untouched.
 * Positions from the generated header (private). */
#include "hmi_link.h"
    .syntax unified
    .arm
    .section .text.stubs, "ax", %progbits
    .align 2

/* main's call into the event loop: link_boot() starts our thread once, then the event loop as before */
    .global link_boot_stub
    .type link_boot_stub, %function
link_boot_stub:
    push {r0-r3, ip, lr}          /* 24 bytes: the stack stays 8-byte aligned */
    bl link_boot
    pop {r0-r3, ip, lr}
    ldr ip, 1f
    bx ip
    .align 2
1:  .word HL_PLT_EXEC
    .size link_boot_stub, . - link_boot_stub

/* the touch emitter's call to QMetaObject::activate(obj, mo, index, argv): link_touch(argv), then activate */
    .global link_touch_stub
    .type link_touch_stub, %function
link_touch_stub:
    push {r0-r3, ip, lr}
    mov r0, r3
    bl link_touch
    pop {r0-r3, ip, lr}
    ldr ip, 2f
    bx ip
    .align 2
2:  .word HL_PLT_ACTIVATE
    .size link_touch_stub, . - link_touch_stub

/* VW's render call inside its own lock (hmi's frame thread, the graphics lock HELD by VW):
 * link_draw() (RAM only: our prepared texts/switches for the page now on layer 1, VW's setters re-take the recursive
 * lock), then the render as before with VW's registers and lr (it returns to VW's wrapper). ARM mode, 24 bytes pushed
 * on VW's 8 (the wrapper's push {r4, lr}): the stack stays 8-byte aligned; no VFP register is touched (soft-float C). */
    .global link_draw_stub
    .type link_draw_stub, %function
link_draw_stub:
    push {r0-r3, ip, lr}
    bl link_draw
    pop {r0-r3, ip, lr}
    ldr ip, 8f
    bx ip
    .align 2
8:  .word HL_DRAW_TO
    .size link_draw_stub, . - link_draw_stub

/* the native Disconnect. Both stubs in .text.disc (link.ld may move that
 * section out of part 0 as one piece).
 * Press: VW's Disconnect handler's first call, SetAppDeviceSwitchToMeida(proxy, 1) (the only place that arms hmi's
 * reset flag): link_disc_press(), then the setter as before (VW's registers and lr untouched) */
    .section .text.disc, "ax", %progbits
    .align 2
    .global link_disc_press_stub
    .type link_disc_press_stub, %function
link_disc_press_stub:
    push {r0-r3, ip, lr}
    bl link_disc_press
    pop {r0-r3, ip, lr}
    ldr ip, 3f
    bx ip
    .align 2
3:  .word HL_DISC_SET
    .size link_disc_press_stub, . - link_disc_press_stub

/* Reset site: VCarPlayProxy's "session closed" (195:2) reads that flag with VW's getter (r0 = the VAppConnectProxy);
 * non-zero = NotifyMediaUsbReset + RequestUSBReset. Here: VW's getter, then link_disc_reset(value): 0 = VW's value back;
 * 1 = the flag disarmed through VW's setter (proxy, 0) and 0 back: hmi's own no-reset branch. 16 bytes pushed (8-aligned). */
    .global link_disc_reset_stub
    .type link_disc_reset_stub, %function
link_disc_reset_stub:
    push {r4, r5, r6, lr}
    mov r4, r0
    ldr ip, 4f
    blx ip
    mov r5, r0
    bl link_disc_reset
    cmp r0, #0
    moveq r0, r5
    beq 6f
    mov r0, r4
    mov r1, #0
    ldr ip, 5f
    blx ip
    mov r0, #0
6:  pop {r4, r5, r6, pc}
    .align 2
4:  .word HL_DISC_GET
5:  .word HL_DISC_SET
    .size link_disc_reset_stub, . - link_disc_reset_stub

/* VW's own keyboard (screen 0xf5) for OUR car name (kbd.c). All five on hmi's
 * page thread (VDisplayTask's). With the link's keyboard flag off each one runs VW's code with VW's registers, stack and
 * lr exactly as the stock bl / b would. 24 bytes pushed and popped before VW's code runs: sp as VW had it (stack
 * arguments untouched). */
    .section .text.kbd, "ax", %progbits
    .align 2
/* VDisplayTask::qt_metacall case 51 (every touch on the page thread), after VW's handler: its `b` to the common exit ->
 * here: link_kbd_tail() (opens the keyboard when our row's tap asked for it), then the same exit (r4 = VW's result) */
    .global link_kbd_tail_stub
    .type link_kbd_tail_stub, %function
link_kbd_tail_stub:
    push {r0-r3, ip, lr}
    bl link_kbd_tail
    pop {r0-r3, ip, lr}
    ldr ip, 10f
    bx ip
    .align 2
10: .word HL_KB_T_TO
    .size link_kbd_tail_stub, . - link_kbd_tail_stub

/* OK / text field: link_kbd_take(page) = 1: ours (the text is taken): VW's Back slot (its close) runs instead of VW's
 * save; 0: VW's own slot, unchanged */
    .global link_kbd_ok_stub
    .type link_kbd_ok_stub, %function
link_kbd_ok_stub:
    push {r0-r3, ip, lr}
    bl link_kbd_take
    cmp r0, #0
    pop {r0-r3, ip, lr}
    ldreq ip, 11f
    ldrne ip, 13f
    bx ip
    .align 2
11: .word HL_KB_OK_FN
    .size link_kbd_ok_stub, . - link_kbd_ok_stub

    .global link_kbd_entry_stub
    .type link_kbd_entry_stub, %function
link_kbd_entry_stub:
    push {r0-r3, ip, lr}
    bl link_kbd_take
    cmp r0, #0
    pop {r0-r3, ip, lr}
    ldreq ip, 12f
    ldrne ip, 13f
    bx ip
    .align 2
12: .word HL_KB_EN_FN
13: .word HL_KB_BK_FN
    .size link_kbd_entry_stub, . - link_kbd_entry_stub

/* Back: link_kbd_back() (the flag off), then VW's Back slot */
    .global link_kbd_back_stub
    .type link_kbd_back_stub, %function
link_kbd_back_stub:
    push {r0-r3, ip, lr}
    bl link_kbd_back
    pop {r0-r3, ip, lr}
    ldr ip, 14f
    bx ip
    .align 2
14: .word HL_KB_BK_FN
    .size link_kbd_back_stub, . - link_kbd_back_stub

/* The field's start text (the activation's copy of VW's name into a 0x81-byte buffer, r1; returns the length byte):
 * link_kbd_fill(buf) = -1: VW's copy, unchanged; else our name was written there and that is the length returned */
    .global link_kbd_fill_stub
    .type link_kbd_fill_stub, %function
link_kbd_fill_stub:
    push {r0-r3, ip, lr}
    mov r0, r1
    bl link_kbd_fill
    cmn r0, #1
    beq 16f
    add sp, sp, #4
    pop {r1-r3, ip, lr}
    bx lr
16: pop {r0-r3, ip, lr}
    ldr ip, 15f
    bx ip
    .align 2
15: .word HL_KB_FILL_FN
    .size link_kbd_fill_stub, . - link_kbd_fill_stub
