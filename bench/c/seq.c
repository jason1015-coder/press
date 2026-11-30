// C reference: 10^5-element-style sum
int main(void) {
    volatile long sum = 0;
    for (long i = 100000; i > 0; i--) {
        sum += i;
    }
    return (int)(sum & 0xFFFFFFFF);
}
