/* Verify libc startup and filesystem behavior through the public Linux ABI. */
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <pty.h>
#include <sys/auxv.h>
#include <sys/select.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <time.h>
#include <pthread.h>
#include <signal.h>
#include <sys/uio.h>
static volatile sig_atomic_t order;
static void child_exited(int n) { order = n; }
static void nested(int n) {
    if(n==SIGUSR2) { order=order*10+2; return; }
    order=1;
    kill(getpid(),SIGUSR2);
    order=order*10+3;
}
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static int count, shared_fd;
static _Thread_local long cookie=17;
static void *worker(void *arg) {
    if(cookie!=17) return NULL;
    cookie=(long)arg;
    for(int i=0;i<3000;i++){
        pthread_mutex_lock(&lock);
        count++;
        pthread_mutex_unlock(&lock);
    }
    if(cookie==1) shared_fd=open("/tmp/shared",O_RDWR|O_CREAT|O_TRUNC,0600);
    return (void *)cookie;
}
#include <sys/wait.h>
#include <string.h>

#define CHECK(test) do { if (!(test)) return __LINE__; } while (0)
static _Thread_local volatile unsigned initialized = 37;
static _Thread_local volatile unsigned empty;
int main(void) {
    CHECK(getauxval(AT_PHDR) && getauxval(AT_PHNUM) && getauxval(AT_PHENT) == 56);
    int master, slave;
    char name[64];
    struct stat pts;
    CHECK(openpty(&master, &slave, NULL, NULL, NULL) == 0);
    CHECK(ttyname_r(slave, name, sizeof name) == 0 && !strncmp(name, "/dev/pts/", 9));
    CHECK(stat(name, &pts) == 0 && S_ISCHR(pts.st_mode) && pts.st_uid == getuid());
    CHECK((pts.st_mode & 0777) == 0600 && chmod(name, 0666) == -1 && errno == EROFS);
    CHECK(write(master, "x\n", 2) == 2);
    // select counts ready bits in both sets and touches only whole words
    // covering nfds. Keep sentinels in the unused part of each fd_set.
    unsigned long bit = 1UL << slave;
    unsigned long sets[2][16] = {{bit, 42}, {bit, 43}};
    struct timeval now = {0};
    CHECK(syscall(SYS_select, slave+1, sets[0], sets[1], NULL, &now) == 2);
    CHECK(sets[0][0] == bit && sets[1][0] == bit && sets[0][1] == 42 && sets[1][1] == 43);
    CHECK(close(master) == 0 && close(slave) == 0);
    CHECK(stat(name, &pts) == -1 && errno == ENOENT);
    CHECK(setgid(1001) == -1 && setgroups(0, NULL) == -1 && getgid() == 1000);
    CHECK(seteuid(getuid()) == 0 && setegid(getgid()) == 0);
    CHECK(seteuid(0) == -1 && errno == EPERM && setegid(0) == -1 && errno == EPERM);
    struct sigaction chld = {.sa_handler=child_exited, .sa_flags=SA_NOCLDSTOP};
    CHECK(sigaction(SIGCHLD, &chld, NULL) == 0);
    int child = fork(), child_status;
    CHECK(child >= 0);
    if (child == 0) {
        sleep(10);
        _exit(1);
    }
    CHECK(kill(child, SIGKILL) == 0 && order == SIGCHLD);
    CHECK(waitpid(child, &child_status, 0) == child && WTERMSIG(child_status) == SIGKILL);
    chld.sa_handler = SIG_DFL;
    CHECK(sigaction(SIGCHLD, &chld, NULL) == 0);
    struct sigaction act={.sa_handler=nested};
    CHECK(sigaction(SIGUSR2,&act,NULL)==0 && sigaction(SIGUSR1,&act,NULL)==0);
    CHECK(kill(getpid(),SIGUSR1)==0 && order==123);
    sigaddset(&act.sa_mask,SIGUSR2);
    CHECK(sigaction(SIGUSR1,&act,NULL)==0 && kill(getpid(),SIGUSR1)==0 && order==132);
    int vf=open("/tmp/vector",O_RDWR|O_CREAT|O_TRUNC,0600);
    CHECK(vf>=0);
    int high=fcntl(vf,F_DUPFD_CLOEXEC,63);
    CHECK(high==63 && fcntl(high,F_GETFD)==FD_CLOEXEC);
    char pieces[6]={0};
    struct iovec src[]={{"abc",3},{0,0},{"def",3}},dst[]={{pieces,2},{pieces+2,4}};
    CHECK(writev(high,src,3)==6 && lseek(vf,0,SEEK_SET)==0);
    CHECK(readv(vf,dst,2)==6 && !memcmp(pieces,"abcdef",6));
    CHECK(close(high)==0 && close(vf)==0 && unlink("/tmp/vector")==0);
    CHECK(initialized == 37 && !empty);
    empty = 42;
    CHECK(empty == 42);
    int dir = open("/tmp", O_DIRECTORY | O_RDONLY);
    CHECK(dir >= 0);
    int fd = openat(dir, "test", O_CREAT | O_RDWR | O_TRUNC, 0600);
    CHECK(fd >= 0);
    CHECK(write(fd, "abc", 3) == 3);
    int other = fcntl(fd, F_DUPFD_CLOEXEC, 9);
    CHECK(other == 9 && fcntl(other, F_GETFD) == FD_CLOEXEC);
    CHECK(lseek(other, 0, SEEK_SET) == 0);
    CHECK(pwrite(fd, "x", 1, 1) == 1);
    char buf[3];
    CHECK(read(fd, buf, 2) == 2 && !memcmp(buf, "ax", 2));
    CHECK(lseek(other, 0, SEEK_CUR) == 2);
    struct stat s, t;
    CHECK(linkat(dir, "test", dir, "hard", 0) == 0);
    CHECK(symlinkat("hard", dir, "soft") == 0);
    CHECK(fstatat(dir, "soft", &s, AT_SYMLINK_NOFOLLOW) == 0 && S_ISLNK(s.st_mode));
    CHECK(readlinkat(dir, "soft", buf, sizeof buf) == 3 && !memcmp(buf, "har", 3));
    CHECK(openat(dir, "soft", O_NOFOLLOW) == -1 && errno == ELOOP);
    struct timespec times[] = {{12345, 0}, {67890, 0}};
    CHECK(futimens(fd, times) == 0);
    times[0].tv_nsec = UTIME_OMIT;
    times[1].tv_sec = 98765;
    CHECK(utimensat(dir, "soft", times, 0) == 0);
    CHECK(fstatat(dir, "soft", &s, 0) == 0 && s.st_atime == 12345 && s.st_mtime == 98765);
    CHECK(fstat(fd, &t) == 0 && t.st_ino == s.st_ino && t.st_nlink == 2);
    CHECK(unlinkat(dir, "test", 0) == 0);
    CHECK(fstat(fd, &t) == 0 && t.st_nlink == 1);
    CHECK(unlinkat(dir, "hard", 0) == 0);
    CHECK(fstat(fd, &t) == 0 && t.st_nlink == 0);
    CHECK(openat(dir, "soft", O_RDONLY) == -1 && errno == ENOENT);
    CHECK(unlinkat(dir, "soft", 0) == 0);
    CHECK(pread(other, buf, 3, 0) == 3 && !memcmp(buf, "axc", 3));
    CHECK(fcntl(other, F_SETFL, O_APPEND) == 0);
    CHECK((fcntl(fd, F_GETFL) & (O_APPEND | O_ACCMODE)) == (O_APPEND | O_RDWR));
    CHECK(write(fd, "z", 1) == 1 && lseek(other, 0, SEEK_CUR) == 4);
    CHECK(fcntl(fd, F_GETFD) == 0 && fcntl(other, F_GETFD) == FD_CLOEXEC);
    CHECK(close(other) == 0 && close(fd) == 0 && close(dir) == 0);
    const char script[] = "#!/bin/sh\nexit 42\n";
    fd = open("/tmp/script", O_WRONLY | O_CREAT | O_TRUNC, 0700);
    CHECK(fd >= 0 && write(fd, script, sizeof script - 1) == sizeof script - 1);
    CHECK(close(fd) == 0);
    int status, pid = fork();
    CHECK(pid >= 0);
    if (!pid) {
        char *const args[] = {"script", NULL};
        execve("/tmp/script", args, NULL);
        _exit(1);
    }
    CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status) && WEXITSTATUS(status) == 42);
    CHECK(unlink("/tmp/script") == 0);
    fd = open("/dev/null", O_RDWR);
    CHECK(fd >= 0 && write(fd, "abc", 3) == 3 && read(fd, buf, 3) == 0);
    CHECK(fstat(fd, &t) == 0 && S_ISCHR(t.st_mode) && close(fd) == 0);
    fd = open("/dev/zero", O_RDONLY);
    CHECK(fd >= 0 && read(fd, buf, 3) == 3 && !memcmp(buf, "\0\0\0", 3));
    CHECK(close(fd) == 0);
    pthread_t threads[4];
    for(long i=0;i<4;i++) CHECK(!pthread_create(&threads[i],NULL,worker,(void *)(i+1)));
    for(long i=0;i<4;i++) {
        void *value=NULL;
        CHECK(!pthread_join(threads[i],&value));
        CHECK(value==(void *)(i+1));
    }
    CHECK(cookie==17 && count==12000);
    CHECK(shared_fd>=3 && write(shared_fd,"ok",2)==2 && close(shared_fd)==0);
    CHECK(unlink("/tmp/shared")==0);
    int ends[2];
    CHECK(pipe(ends) == 0);
    int copy = dup(ends[0]);
    CHECK(copy >= 0 && fcntl(copy, F_SETFL, O_NONBLOCK) == 0);
    CHECK((fcntl(ends[0], F_GETFL) & O_NONBLOCK) && !(fcntl(ends[1], F_GETFL) & O_NONBLOCK));
    CHECK(read(ends[0], buf, 1) == -1 && errno == EAGAIN);
    CHECK(fcntl(ends[0], F_SETFL, 0) == 0 && !(fcntl(copy, F_GETFL) & O_NONBLOCK));
    CHECK(close(ends[0]) == 0 && close(ends[1]) == 0 && close(copy) == 0);
    return 0;
}
