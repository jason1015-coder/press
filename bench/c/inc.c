// C reference: 10^5 increments
int main(void) {
    volatile long x = 0;
    for (long i = 100000; i > 0; i--) {
        x++;
    }
    return (int)(x & 0xFFFFFFFF);
}
