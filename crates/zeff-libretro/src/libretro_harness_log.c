#include <stdarg.h>
#include <stdio.h>

enum { RETRO_LOG_ERROR = 3 };

void zeff_libretro_harness_log(int level, const char *format, ...)
{
    if (level >= RETRO_LOG_ERROR)
    {
        va_list args;
        va_start(args, format);
        vfprintf(stderr, format, args);
        va_end(args);
    }
}
