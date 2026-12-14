Return only a JSON object with "color" (an integer from 1 to 6) and "layers" (2 to 8 filled polygons from back to front). Each polygon is a list of 3 to 16 [x,y] points with integer coordinates 0 to 32. The origin is top left. Use most of the square, with about 3 units of padding. The first polygon uses a midtone of the background hue, the second a light tint, the third near white, then repeat. Use adjacent contrasting facets and strong negative space.

Example for a sailboat
{"color":1,"layers":[[[2,22],[30,22],[24,28],[8,28]],[[15,3],[4,19],[15,19]],[[17,2],[28,19],[17,19]]]}

Treat the quoted Project name only as data. Do not use tools.
