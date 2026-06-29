#include <stdarg.h>
#include <unistd.h>
#include <stdint.h>

int sd_notify(int unset_environment, const char *state) { return 0; }
int sd_pid_notify(pid_t pid, int unset_environment, const char *state) { return 0; }
int sd_notifyf(int unset_environment, const char *fmt, ...) { return 0; }
int sd_pid_notifyf(pid_t pid, int unset_environment, const char *fmt, ...) { return 0; }
int sd_booted(void) { return 0; }
int sd_listen_fds(int unset_environment) { return 0; }
int sd_is_fifo(int fd, const char *path) { return 0; }
int sd_is_socket(int fd, int family, int type, int listening) { return 0; }
int sd_is_socket_inet(int fd, int family, int type, int listening, uint16_t port) { return 0; }
int sd_is_mq(int fd, const char *path) { return 0; }
int sd_is_special(int fd, const char *path) { return 0; }
int sd_login_monitor_new(const char *category, void **ret) { return -1; }
void sd_journal_print(int priority, const char *fmt, ...) {}
void sd_journal_send(const char *fmt, ...) {}
void sd_journal_perror(const char *msg) {}
int sd_watchdog_enabled(int unset_environment, uint64_t *usec) { if (usec) *usec = 0; return 0; }
