/* musl (the static 32-bit ARM build for LG TVs) has no pthread_clockjoin_np: the same by asking every 2 ms (chiaki uses it only
 * where a thread is waited for with a limit) */
#ifndef VIT_MUSL_H
#define VIT_MUSL_H
#include <errno.h>
#include <pthread.h>
#include <time.h>
int pthread_tryjoin_np(pthread_t, void **);
static inline int pthread_clockjoin_np(pthread_t t, void **r, clockid_t clock, const struct timespec *until)
{
	for(;;)
	{
		int e = pthread_tryjoin_np(t, r);
		if(e != EBUSY)
			return e;
		struct timespec now, nap = { 0, 2000000 };
		clock_gettime(clock, &now);
		if(now.tv_sec > until->tv_sec || (now.tv_sec == until->tv_sec && now.tv_nsec >= until->tv_nsec))
			return ETIMEDOUT;
		nanosleep(&nap, 0);
	}
}
#endif
