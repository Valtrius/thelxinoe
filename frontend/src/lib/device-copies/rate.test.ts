import { expect, it } from 'vitest';
import { TransferRate } from './rate';

it('measures the rate of the last seconds of a transfer', () => {
  const rate = new TransferRate(5000);
  rate.add(0, 0);
  rate.add(500, 1000);
  expect(rate.get()).toBeNull();
  rate.add(1000, 2000);
  expect(rate.get()).toBe(2000);
  // A faster stretch replaces what is older than the window.
  for (let at = 2000; at <= 12000; at += 1000)
    rate.add(at, 2000 + (at - 1000) * 10);
  expect(rate.get()).toBe(10_000);
  rate.reset();
  expect(rate.get()).toBeNull();
});
