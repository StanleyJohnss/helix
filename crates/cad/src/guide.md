A `.hcad` file is JSON: a parametric model in millimetres and degrees, Z up, front towards -Y. Every number may be an expression string over parameters: "width - 2 * wall", with ^, comparisons, pi, abs sqrt floor ceil round sin cos tan asin acos atan atan2 hypot min max clamp if(test, yes, no). Unknown fields are refused with the list of known ones.

{"schema_version": 1, "title": "Box with a lid", "params": {
  "width": {"value": 60, "min": 30, "max": 120, "step": 1, "unit": "mm", "label": "Width", "group": "Size"},
  "wall": {"value": 2, "min": 1.2, "max": 4, "step": 0.2, "label": "Wall"},
  "play": 0.3, "inner": "width - 2 * (wall + play)"},
 "parts": [
  {"id": "case", "name": "Case", "material": "petg", "fixed": true, "shape":
    {"op": "shell", "wall": "wall", "open": "top", "of":
      {"op": "fillet", "r": 4, "edges": "vertical", "of": {"op": "box", "name": "case", "size": ["width", 40, 25]}}}},
  {"id": "lid", "name": "Lid", "material": "petg", "at": [0, 0, 25], "explode": [0, 0, 30], "shape":
    {"op": "union", "of": [
      {"op": "extrude", "name": "lid", "h": 2, "sketch": {"op": "rect", "size": ["width", 40], "r": 4}},
      {"op": "extrude", "name": "rim", "h": 3, "at": [0, 0, -3], "sketch": {"op": "difference", "of": [
        {"op": "rect", "size": ["inner", "40 - 2 * (wall + play)"], "r": 1.7}, {"op": "rect", "size": ["inner - 3", "37 - 2 * (wall + play)"], "r": 0.5}]}}]}}]}

Also at the top: "description", "tolerance" (0.02), "materials": {"red": {"base": "pla", "color": "#ff0000"}}, "shapes": {"name": shape} for reuse with {"op": "use", "shape": "name"}.
Part: id, name, material (pla petg abs nylon tpu aluminum steel ...), at, rotate, explode, infill (percent), fixed, bought, shape. A bought part is in the parts list and is not printed.

Any shape takes at [x,y,z], rotate [x,y,z], name (names its faces: lid.top, lid.side, bore.side) and when (an expression; 0 leaves it out).
Box, cylinder, cone, extrude and thread stand on z = 0 centered in x and y; sphere and torus are centered. r or d everywhere.
Solids: box size; cylinder r h; cone r1 r2 h (or d1 d2); sphere r; torus major minor; extrude sketch h (draft, twist, center); revolve sketch angle (sketch x is the radius, y becomes z); loft sections [{sketch, at, rotate}] smooth; sweep sketch with path [[x,y,z]..] (bend radius or smooth) or helix {r, pitch, turns}; thread size "M10" (or d pitch) length, internal, clearance, left; gear module teeth h bore, pressure_angle backlash shift helix_angle.
Changes: fillet r / chamfer size with edges; shell wall open (top, bottom, left, right, front, back or a list); hole points [[x,y,z]..] with d or size "M3" and fit close|normal|loose|tap, depth (through if missing), direction, counterbore {d, depth}, countersink {d, angle}.
edges: all, convex, concave, vertical, top, bottom, x, y, z, {"face": "lid.top"}, {"between": ["a.top", "b.side"]}, {"box": [corner, corner]}, {"near": [x,y,z]} or a list.
Both solids and sketches, on "of" (a shape or list): union, difference (the first minus the rest), intersection, linear_pattern count step (count2 step2), circular_pattern count (angle, axis, center), repeat count var ("i" from 0), mirror across x|y|z (keep), scale by, move, use. Solids only: hull.
Sketches: rect size r; circle r; slot length width; polygon points or sides with r or flats, round; path start steps [[x,y] | {to, through}]; text text size font align (size is the capital height); gear; offset by; round r (inner).

joints: [{id, type: fixed|revolute|prismatic|free, parent, child, axis, origin (the child's place), limits [low, high], value, speed, friction (N mm for revolute, N for prismatic; without it a hinge falls shut), follows: other joint, ratio}].
simulation: {"stress": [{"name", "part", "fixed": [region..], "loads": [{"at": region, "force": [x,y,z] in N}]}], "motion": {"seconds": 3, "gravity", "ground", "pushes": [{"part", "at", "impulse" in N s}]}}. A region is {"face": label}, {"box": [corner, corner]} or {"sphere": [x,y,z,r]} in the part's coordinates.

Work: create or edit the file, run check, simulate when it carries a load or moves, look at image, fix, then show. Printed parts that move or fit together need 0.2 to 0.4 mm between them; walls 1.2 mm or more; overhangs up to 45 degrees print without support.
