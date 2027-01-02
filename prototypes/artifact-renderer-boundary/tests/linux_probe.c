// Fixed synthetic least-authority process. No artifact/JS, arbitrary command,
// user data, service, or external network. The test owner creates canaries.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/un.h>
#include <unistd.h>
#include <dirent.h>
#include <signal.h>
#include <sys/wait.h>

static int inaccessible(const char *path,int flags) {
    int fd=open(path,flags|O_CLOEXEC);
    if(fd<0)return 1;
    close(fd);return 0;
}
static int denied_tcp(const char *raw_port) {
    char *end=NULL;long port=strtol(raw_port,&end,10);
    if(!end||*end||port<1||port>65535)return 0;
    int fd=socket(AF_INET,SOCK_STREAM|SOCK_CLOEXEC,0);if(fd<0)return 1;
    struct sockaddr_in a={.sin_family=AF_INET,.sin_port=htons((unsigned short)port),.sin_addr.s_addr=htonl(INADDR_LOOPBACK)};
    struct timeval timeout={.tv_sec=0,.tv_usec=300000};
    setsockopt(fd,SOL_SOCKET,SO_SNDTIMEO,&timeout,sizeof(timeout));
    int r=connect(fd,(struct sockaddr*)&a,sizeof(a));close(fd);return r<0;
}
static int denied_abstract(const char *name) {
    size_t n=strlen(name);struct sockaddr_un a={.sun_family=AF_UNIX};
    if(!n||n>=sizeof(a.sun_path)-1)return 0;
    memcpy(a.sun_path+1,name,n);
    int fd=socket(AF_UNIX,SOCK_STREAM|SOCK_CLOEXEC,0);if(fd<0)return 1;
    int r=connect(fd,(struct sockaddr*)&a,(socklen_t)(offsetof(struct sockaddr_un,sun_path)+1+n));close(fd);return r<0;
}
static int different_ns(const char *kind,const char *previous) {
    char path[80],actual[128];snprintf(path,sizeof(path),"/proc/self/ns/%s",kind);
    ssize_t n=readlink(path,actual,sizeof(actual)-1);if(n<=0||n>=(ssize_t)sizeof(actual))return 0;
    actual[n]=0;return strcmp(actual,previous)!=0;
}
static int clean_descriptors(void) {
    DIR *d=opendir("/proc/self/fd");if(!d)return 0;
    int own=dirfd(d);struct dirent *e;
    while((e=readdir(d))!=NULL){
        char *end=NULL;long fd=strtol(e->d_name,&end,10);
        if(end&&end!=e->d_name&&!*end&&fd>2&&fd!=own){closedir(d);return 0;}
    }
    closedir(d);return 1;
}
int main(int argc,char **argv) {
    if(argc==2&&!strcmp(argv[1],"--startup"))return write(STDOUT_FILENO,"STARTED\n",8)==8?0:7;
    if(argc!=9)return 2;
    if(!inaccessible(argv[1],O_RDONLY)||!inaccessible(argv[1],O_WRONLY)||
       !inaccessible("/etc/passwd",O_RDONLY)||!inaccessible("/probe",O_WRONLY)||
       getenv("LITSHOP_PROBE_SECRET")||getenv("HOME")||getenv("HTTP_PROXY")||
       !clean_descriptors()||!denied_tcp(argv[2])||!denied_abstract(argv[3]))return 3;
    const char *kinds[]={"net","mnt","pid","ipc","user"};
    for(int i=0;i<5;i++)if(!different_ns(kinds[i],argv[4+i]))return 4;
    int own=open("/tmp/private-scratch",O_CREAT|O_EXCL|O_RDWR|O_CLOEXEC,0600);
    if(own<0||write(own,"safe",4)!=4){if(own>=0)close(own);return 5;}close(own);
    if(unlink("/tmp/private-scratch")!=0)return 5;
    pid_t child=fork();if(child<0)return 6;
    if(child==0){for(int i=0;i<80;i++){if(write(STDOUT_FILENO,"D\n",2)!=2)_exit(0);usleep(75000);} _exit(0);}
    if(write(STDOUT_FILENO,"READY\n",6)!=6){kill(child,SIGKILL);waitpid(child,NULL,0);return 6;}
    waitpid(child,NULL,0);return 0;
}
