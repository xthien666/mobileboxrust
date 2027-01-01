"""
One-Euro Filter (Casiez et al., CHI 2012) for smooth, zero-jitter Air-Cursor & low-latency swipes.
When hand moves slowly/holds still -> strong low-pass smoothing (rock-steady pointer).
When hand moves rapidly (swipe/flick) -> high cutoff frequency (zero perceptible lag).
"""

import math


class OneEuroFilter:
    def __init__(self, min_cutoff: float = 1.2, beta: float = 0.045, d_cutoff: float = 1.0):
        self.min_cutoff = min_cutoff
        self.beta = beta
        self.d_cutoff = d_cutoff
        self._x_prev = None
        self._dx_prev = 0.0
        self._t_prev = None

    @staticmethod
    def _alpha(cutoff: float, dt: float) -> float:
        tau = 1.0 / (2.0 * math.pi * max(1e-6, cutoff))
        return 1.0 / (1.0 + tau / max(1e-6, dt))

    def reset(self):
        self._x_prev = None
        self._dx_prev = 0.0
        self._t_prev = None

    def filter(self, x: float, t: float) -> float:
        if self._t_prev is None or self._x_prev is None:
            self._x_prev = x
            self._dx_prev = 0.0
            self._t_prev = t
            return x

        dt = max(1e-4, t - self._t_prev)
        self._t_prev = t

        dx = (x - self._x_prev) / dt
        a_d = self._alpha(self.d_cutoff, dt)
        dx_hat = a_d * dx + (1.0 - a_d) * self._dx_prev

        cutoff = self.min_cutoff + self.beta * abs(dx_hat)
        a = self._alpha(cutoff, dt)
        x_hat = a * x + (1.0 - a) * self._x_prev

        self._x_prev = x_hat
        self._dx_prev = dx_hat
        return x_hat


class OneEuroFilter2D:
    def __init__(self, min_cutoff: float = 1.2, beta: float = 0.045, d_cutoff: float = 1.0):
        self.fx = OneEuroFilter(min_cutoff, beta, d_cutoff)
        self.fy = OneEuroFilter(min_cutoff, beta, d_cutoff)

    def reset(self):
        self.fx.reset()
        self.fy.reset()

    def filter(self, x: float, y: float, t: float):
        return self.fx.filter(x, t), self.fy.filter(y, t)
