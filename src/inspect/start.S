/* Enter exclusively from synchronized LPC2146 ROM ISP, already using its clock. */
.syntax unified
.cpu arm7tdmi
.arm
.equ MEMMAP, 0xe01fc040
.equ USER_FLASH, 1
.equ VECTOR_BYTES, 64
.equ MAILBOX, 0x40004000
.equ STACK_TOP, 0x40007000
.equ ISP_RESULT, 0x40004100
.equ IAP_ENTRY, 0x7ffffff1
.equ REINVOKE_ISP, 57
.section .text.entry,"ax",%progbits
.global _inspect_start
.type _inspect_start,%function
_inspect_start:
    msr cpsr_c, #0xd3
    ldr sp, =STACK_TOP
    ldr r0, =MEMMAP
    mov r1, #USER_FLASH
    str r1, [r0]
    ldr r2, [r0]
    and r2, r2, #3
    cmp r1, r2
    bne return_to_isp
    /* Physical address zero cannot be represented by a Rust reference. */
    sub sp, sp, #VECTOR_BYTES
    mov r1, sp
    mov r2, #0
1:  ldr r3, [r2]
    str r3, [r1, r2]
    add r2, r2, #4
    cmp r2, #VECTOR_BYTES
    bne 1b
    ldr r0, =MAILBOX
    adr lr, return_to_isp
    ldr r2, =inspect
    bx r2
return_to_isp:
    adr r0, isp_command
    ldr r1, =ISP_RESULT
    ldr r2, =IAP_ENTRY
    bx r2
.balign 4
isp_command:
    .word REINVOKE_ISP, 0, 0, 0, 0
    .ltorg
