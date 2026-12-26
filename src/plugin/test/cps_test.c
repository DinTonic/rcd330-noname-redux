/* Host test for wcpbind's "cp" (the CarPlay start in order): the copy of the radio's start script with the
 * wait line, its refusals, and the /proc/net/tcp listener check. Built by src/plugin/test/run_cps_test.sh. */
#define main wcpbind_main
#include "../wcpbind.c"
#undef main

static int fails;
static void ok(int c, const char *what)
{
    printf("%s %s\n", c ? "PASS" : "FAIL", what);
    fails += !c;
}
static long build(const char *in, char *out)
{
    char why[160] = "";
    long n = cps_build(in, (long)strlen(in), out, why, sizeof why);
    if (n <= 0)
        printf("     refused: %s\n", why);
    return n;
}
static int tcpfile(const char *dir, const char *name, const char *body)
{
    static char p[512];
    snprintf(p, sizeof p, "%s/%s", dir, name);
    FILE *f = fopen(p, "w");
    if (!f)
        return 0;
    fputs("  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n", f);
    fputs(body, f);
    fclose(f);
    tcp_path = p;
    return listens_3722();
}

int main(int argc, char **argv)
{
    static char in[MAXF], out[MAXF];
    if (argc < 3) {
        fprintf(stderr, "usage: cps_test <the radio's start_carplay.sh or -> <scratch dir>\n");
        return 2;
    }
    if (strcmp(argv[1], "-")) { /* the real script, read at test time only (never kept in the repository) */
        long n = slurp(argv[1], in);
        ok(n > 0, "the radio's start script read");
        in[n > 0 ? n : 0] = 0;
        long m = build(in, out);
        ok(m == n + (long)strlen(CPS_LINE), "its copy = the script + exactly the wait line");
        char *at = memmem(out, m, CPS_LINE, strlen(CPS_LINE));
        ok(at && !strncmp(at + strlen(CPS_LINE), "./carplay_App &", 15), "the wait line right before ./carplay_App &");
        ok(at && !memcmp(out, in, at - out) && !memcmp(at + strlen(CPS_LINE), in + (at - out), n - (at - out)),
           "every other byte as in the radio's script");
        out[m > 0 ? m : 0] = 0;
        ok(build(out, in) == 0, "a copy that has our line already: refused");
    }
    ok(build("\nsource sourceme.sh\ncd /carplay/bin\n./iap2d &\n( sleep 3; _=./carplayd ./carplayd ) &\n./carplay_App &\n", out) > 0,
       "the emulator's carplayd lines (cpfix, cpdelay): accepted");
    ok(build("./iap2d &\n./carplayd &\n./carplay_App &", out) > 0, "no newline at the end: accepted");
    ok(build("./iap2d &\n./carplayd &\n#./carplay_App &\n", out) == 0, "carplay_App line commented out: refused");
    ok(build("./iap2d &\n./carplayd &\n./carplay_App &\n./carplay_App &\n", out) == 0, "two carplay_App lines: refused");
    ok(build("./iap2d &\n./carplay_App &\n./carplayd &\n", out) == 0, "carplayd after carplay_App: refused");
    ok(build("./iap2d &\n#./carplayd &\n./carplay_App &\n", out) == 0, "carplayd only in a comment: refused");
    ok(build("./carplayd &\r\n./carplay_App &\r\n", out) == 0, "CR line ends: refused");
    ok(build("./carplayd &\n./carplay_App & > /dev/null\n", out) == 0, "a changed carplay_App line: refused");
    ok(build("./carplayd &\n  ./carplay_App &  \n", out) > 0, "blanks around the line: accepted");
    const char *d = argv[2];
    ok(tcpfile(d, "t1", "   0: 0100007F:0E8A 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1\n") == 1,
       "listener 127.0.0.1:3722: listening");
    ok(tcpfile(d, "t2", "   0: 00000000:0E8A 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1\n") == 1,
       "listener *:3722: listening");
    ok(tcpfile(d, "t3", "   0: 0100007F:0E8B 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1\n"
                        "   1: 0100007F:9E8A 0100007F:0E8A 01 00000000:00000000 00:00000000 00000000     0        0 2\n") == 0,
       "other port listening, a connection TO 3722: not listening");
    ok(tcpfile(d, "t4", "   0: 0100007F:0E8A 0100007F:EC5C 01 00000000:00000000 00:00000000 00000000     0        0 1\n") == 0,
       "3722 only in an established line: not listening");
    ok(tcpfile(d, "t5", "") == 0, "empty table: not listening");
    tcp_path = "/nonexistent/tcp";
    ok(listens_3722() == 0, "no table: not listening");
    printf("cps test: %d FAIL\n", fails);
    return fails ? 1 : 0;
}
