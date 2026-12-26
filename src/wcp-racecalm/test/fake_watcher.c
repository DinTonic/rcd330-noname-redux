/* A made-up "watcher" for sites.py's test (run_tests.sh): two 100 ms waits in loops and one 50 ms wait, each as
 * "ldr r0, =<us>" + "bl usleep" (written in assembly so the compiler cannot keep the value in another register). */
#include <fcntl.h>
#include <unistd.h>

#define NAP(us) __asm__ volatile("ldr r0, =" #us "\n\tbl usleep\n\t.ltorg" ::: "r0", "r1", "r2", "r3", "r12", "lr", "memory", "cc")

static void __attribute__((noinline)) wait_open(const char *n) {
    int fd;
    while ((fd = open(n, O_RDONLY)) >= 0) { close(fd); NAP(100000); }
}

static void __attribute__((noinline)) wait_medium(const char *n) {
    int fd;
    while ((fd = open(n, O_RDONLY)) < 0) NAP(100000);
    close(fd);
}

int main(int argc, char **argv) {
    if (argc < 2) return 1;
    wait_open(argv[1]);
    NAP(50000);
    wait_medium(argv[1]);
    usleep(1);   /* a plain call too (so usleep is linked even without the assembly) */
    return 0;
}
