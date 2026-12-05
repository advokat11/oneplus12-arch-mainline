// Online f2fs resize via F2FS_IOC_RESIZE_FS (the kernel migrates data out of
// the tail and commits with a checkpoint; on failure nothing changes).
// usage: f2fs_shrink <mountpoint> <new_size_in_fs_blocks>
//        f2fs_shrink <mountpoint> --query   (prints block size / block count)
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/statfs.h>
#include <unistd.h>

#define F2FS_IOCTL_MAGIC 0xf5
#define F2FS_IOC_RESIZE_FS _IOW(F2FS_IOCTL_MAGIC, 16, uint64_t)
#define F2FS_SUPER_MAGIC 0xF2F52010

int main(int argc, char **argv)
{
	if (argc != 3) {
		fprintf(stderr, "usage: %s <mnt> <blocks>|--query\n", argv[0]);
		return 2;
	}
	struct statfs st;
	if (statfs(argv[1], &st)) { perror("statfs"); return 1; }
	if ((uint32_t)st.f_type != F2FS_SUPER_MAGIC) {
		fprintf(stderr, "%s is not f2fs\n", argv[1]);
		return 1;
	}
	printf("bsize=%ld blocks=%llu free=%llu\n", (long)st.f_bsize,
	       (unsigned long long)st.f_blocks, (unsigned long long)st.f_bfree);
	if (!strcmp(argv[2], "--query"))
		return 0;

	char *end;
	errno = 0;
	unsigned long long n = strtoull(argv[2], &end, 10);
	if (errno || *end || n == 0) { fprintf(stderr, "bad block count\n"); return 2; }

	int fd = open(argv[1], O_RDONLY | O_DIRECTORY);
	if (fd < 0) { perror("open"); return 1; }
	uint64_t blocks = n;
	if (ioctl(fd, F2FS_IOC_RESIZE_FS, &blocks)) {
		int e = errno;
		fprintf(stderr, "F2FS_IOC_RESIZE_FS(%llu) failed: %s (%d)\n", n, strerror(e), e);
		return 1;
	}
	close(fd);
	printf("resized to %llu blocks\n", n);
	return 0;
}
