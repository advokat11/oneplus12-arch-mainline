// reboot(LINUX_REBOOT_CMD_RESTART2, "<arg>") without libc, e.g. "bootloader".
// Build: aarch64-linux-gnu-gcc -Os -static -nostdlib -fno-stack-protector -o rebootarg rebootarg.c
#define SYS_sync 81
#define SYS_reboot 142
#define MAGIC1 0xfee1dead
#define MAGIC2 0x28121969
#define CMD_RESTART2 0xA1B2C3D4

static long sys(long n, long a, long b, long c, long d)
{
	register long x8 asm("x8") = n;
	register long x0 asm("x0") = a;
	register long x1 asm("x1") = b;
	register long x2 asm("x2") = c;
	register long x3 asm("x3") = d;
	asm volatile("svc 0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3) : "memory");
	return x0;
}

void __attribute__((noreturn)) _start_c(long *sp)
{
	long argc = sp[0];
	char **argv = (char **)(sp + 1);
	const char *arg = argc > 1 ? argv[1] : "bootloader";
	sys(SYS_sync, 0, 0, 0, 0);
	sys(SYS_reboot, MAGIC1, MAGIC2, CMD_RESTART2, (long)arg);
	for (;;)
		sys(93 /* exit */, 1, 0, 0, 0);
}

asm(".global _start\n_start:\n mov x0, sp\n b _start_c\n");
