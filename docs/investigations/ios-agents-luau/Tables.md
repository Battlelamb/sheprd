# Agents benchmark tables

Times are medians unless indicated. See [the method](README.md) for scope and exclusions.

## Prototype

| Stage | Runs | First ms | Luau rows per run | Hitches |
| --- | --- | --- | --- | --- |
| smoke-luau | 1 | 52.344 | 80.000 | 0 |
| per-row-swift | 1 | 8.212 | 0.000 | 1 |
| per-row-luau | 1 | 41.733 | 800.000 | 0 |
| memoized-luau | 3 | 13.065 | 80.000 | 0 |
| memoized-swift | 3 | 6.886 | 0.000 | 0 |

## Layout probe

| Process | First ms | Hit 1 | Hit 2 | Schema change | Hit 3 |
| --- | --- | --- | --- | --- | --- |
| 1 | 10.327 | 0.964 | 0.163 | 1.776 | 0.329 |
| 2 | 13.854 | 0.752 | 0.057 | 2.774 | 0.677 |
| 3 | 8.420 | 0.609 | 0.048 | 1.924 | 0.387 |

## Fresh processes

| Engine | Runs | Preload start ms | Setup ms | Model ms | Total ms |
| --- | --- | --- | --- | --- | --- |
| UIKit | 7 | 0.002 | 0.004 | 5.346 | 18.316 |
| Luau uncached | 1 | 0.001 | 12.072 | 17.889 | 31.518 |
| Luau on demand | 7 | 0.001 | 3.490 | 8.683 | 21.883 |
| Luau preloaded | 7 | 5.445 | 0.187 | 5.295 | 20.176 |

## Native rows first

| Agents | Plan | Pass | First ms | Wait ms | Extra ms | Combined ms | Combined CPU ms | Saved |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 80 | cached | forced | 3.647 | 0.141 | 3.648 | 7.300 | 7.300 |  |
| 80 | cached | before | 3.804 | 0.180 | 3.802 | 7.557 | 7.556 |  |
| 80 | cached | after | 3.968 | 0.210 | 0.000 | 3.968 | 3.951 | 47.5% |
| 80 | compiled | forced | 3.659 | 0.271 | 3.647 | 7.306 | 7.305 |  |
| 80 | compiled | before | 3.691 | 0.295 | 3.847 | 7.530 | 7.529 |  |
| 80 | compiled | after | 3.902 | 0.322 | 0.000 | 3.902 | 3.897 | 48.2% |
| 400 | cached | forced | 18.631 | 0.202 | 18.720 | 37.330 | 37.326 |  |
| 400 | cached | before | 18.299 | 0.210 | 18.719 | 37.332 | 37.332 |  |
| 400 | cached | after | 19.843 | 0.258 | 0.000 | 19.843 | 19.766 | 46.8% |
| 400 | compiled | forced | 18.624 | 0.349 | 18.771 | 37.441 | 37.440 |  |
| 400 | compiled | before | 18.783 | 0.358 | 18.669 | 37.437 | 37.427 |  |
| 400 | compiled | after | 19.590 | 0.395 | 0.000 | 19.590 | 19.544 | 47.7% |

## Ready template, upstream

| Agents | Operation | Clock | UIKit ms | Luau ms | Paired Δ ms | 95% interval ms | UIKit p90 | Luau p90 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 80 | New list | thread | 4.169 | 4.241 | 0.038 | -0.013 to 0.080 | 4.375 | 4.406 |
| 80 | New list | elapsed | 4.169 | 4.241 | 0.038 | -0.012 to 0.075 | 4.375 | 4.406 |
| 80 | No change | thread | 0.825 | 0.834 | 0.002 | -0.005 to 0.018 | 0.884 | 0.894 |
| 80 | No change | elapsed | 0.832 | 0.834 | 0.002 | -0.005 to 0.016 | 0.885 | 0.896 |
| 80 | One row changed | thread | 0.859 | 0.864 | 0.002 | -0.004 to 0.008 | 0.914 | 0.910 |
| 80 | One row changed | elapsed | 0.859 | 0.864 | 0.003 | -0.004 to 0.007 | 0.915 | 0.911 |
| 400 | New list | thread | 18.882 | 18.804 | -0.051 | -0.172 to 0.083 | 19.300 | 19.221 |
| 400 | New list | elapsed | 18.889 | 18.827 | -0.054 | -0.172 to 0.089 | 19.314 | 19.243 |
| 400 | No change | thread | 3.878 | 3.896 | -0.017 | -0.052 to 0.061 | 4.137 | 4.074 |
| 400 | No change | elapsed | 3.880 | 3.904 | -0.017 | -0.052 to 0.061 | 4.148 | 4.089 |
| 400 | One row changed | thread | 3.956 | 3.897 | -0.023 | -0.072 to 0.010 | 4.079 | 4.073 |
| 400 | One row changed | elapsed | 3.966 | 3.897 | -0.024 | -0.072 to 0.013 | 4.113 | 4.080 |

## Ready template, reuse

| Agents | Operation | Clock | UIKit ms | Luau ms | Paired Δ ms | 95% interval ms | UIKit p90 | Luau p90 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 80 | New list | thread | 3.888 | 3.887 | -0.022 | -0.068 to 0.038 | 4.097 | 4.122 |
| 80 | New list | elapsed | 3.890 | 3.887 | -0.009 | -0.064 to 0.047 | 4.130 | 4.160 |
| 80 | No change | thread | 0.774 | 0.772 | 0.005 | -0.010 to 0.016 | 0.869 | 0.891 |
| 80 | No change | elapsed | 0.774 | 0.772 | 0.003 | -0.009 to 0.013 | 0.884 | 0.906 |
| 80 | One row changed | thread | 0.785 | 0.781 | 0.001 | -0.007 to 0.011 | 0.876 | 0.880 |
| 80 | One row changed | elapsed | 0.785 | 0.781 | -0.001 | -0.008 to 0.009 | 0.881 | 0.886 |
| 400 | New list | thread | 19.180 | 19.177 | -0.015 | -0.215 to 0.165 | 19.604 | 19.704 |
| 400 | New list | elapsed | 19.214 | 19.187 | -0.006 | -0.220 to 0.141 | 19.672 | 19.721 |
| 400 | No change | thread | 3.864 | 3.889 | 0.021 | -0.032 to 0.085 | 4.045 | 4.090 |
| 400 | No change | elapsed | 3.865 | 3.890 | 0.021 | -0.030 to 0.085 | 4.047 | 4.096 |
| 400 | One row changed | thread | 3.922 | 3.899 | -0.014 | -0.087 to 0.048 | 4.238 | 4.191 |
| 400 | One row changed | elapsed | 3.934 | 3.900 | -0.021 | -0.086 to 0.048 | 4.246 | 4.204 |

## Scrolling with updates

| Session | Engine | First ms | Frames | FPS | Hitches | Hitch ms/s | Worst ms |
| --- | --- | --- | --- | --- | --- | --- | --- |
| upstream | swift | 7.371 | 6458 | 59.916 | 9 | 1.237 | 33.333 |
| upstream | luau | 7.216 | 6458 | 59.926 | 8 | 1.236 | 33.333 |
| reuse | swift | 7.310 | 6457 | 59.898 | 11 | 1.546 | 33.333 |
| reuse | luau | 7.325 | 6452 | 59.805 | 15 | 2.779 | 100.621 |

## Static fleet

| Trial | First ms | Bindings | Hitches |
| --- | --- | --- | --- |
| minute-change | 7.533 | 80 | 4 |
| same-minute | 7.034 | 0 | 3 |
