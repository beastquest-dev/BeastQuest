// Check the contract of the installed policy on a private fixture tree.
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <unistd.h>

int main(int argc, char **argv) {
    assert(argc == 2);
    assert(chdir(argv[1]) == 0);
    int signal = 0;
    struct rlimit limit;
    assert(prctl(PR_GET_PDEATHSIG, &signal) == 0 && signal == SIGKILL);
    assert(prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1);
    assert(prctl(PR_GET_SECCOMP) == 2);
    assert(getrlimit(RLIMIT_CORE, &limit) == 0 && limit.rlim_max == 0);
    assert(fcntl(3, F_GETFD) == -1 && errno == EBADF);
    assert(open("private/decoy", O_RDONLY) == -1 && errno == EACCES);
    assert(open("src/Sample.cs", O_RDONLY) >= 0);
    assert(open("src/Sample.cs", O_WRONLY) == -1 && errno == EACCES);
    assert(open("cache/decoy", O_WRONLY) == -1 && errno == EACCES);
    assert(truncate("cache/decoy", 0) == -1 && (errno == EPERM || errno == EACCES));
    assert(open("tmp/ok", O_CREAT | O_EXCL | O_WRONLY, 0600) >= 0);
    puts("PASS native policy, descriptors, parent signal and core limit");
}
