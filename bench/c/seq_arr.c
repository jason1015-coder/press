// C reference: 10^5-element array fill + sum (matches seq_arr.pressl).
#include <stdlib.h>
int main(void) {
    volatile long n = 100000;
    double *a = (double *)calloc((size_t)n, sizeof(double));
    if (!a) return 1;
    for (long i = n; i > 0; i--) {
        a[i - 1] = (double)i;
    }
    volatile double acc = 0;
    for (long i = n; i > 0; i--) {
        acc += a[i - 1];
    }
    long out = (long)acc;
    free(a);
    return (int)(out & 0xFFFFFFFF);
}
