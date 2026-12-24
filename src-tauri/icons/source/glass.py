"""Renders the FromZero icon: a zero made of glass, and a streak of light that
goes through it and is bent on the way, as the launcher bends the desktop.

    pip install bpy numpy        # Blender as a Python module
    python glass.py              # writes large.png, medium.png and small.png

Then run build.py. Sizes up to 24 px are drawn by hand in 16.svg, 20.svg and
24.svg; what is rendered here is used from 30 px up.
"""

import math
import sys
from pathlib import Path

import bpy
import numpy as np

HERE = Path(__file__).resolve().parent
ANGLE = -0.72  # of the streak, from upright
UP = np.array([math.sin(-ANGLE), math.cos(-ANGLE)])  # the way it goes: up and right

DEEP = ["#04164A", "#1B50C8", "#6DB2FA", "#FFFFFF"]
VIVID = ["#06205F", "#1C55D6", "#5AA6FA", "#D6ECFF"]

# Smaller pictures get a wider hole, a wider and purer streak and fuller colours.
#   size, samples, glass, outer half size, hole half size,
#   streak: half width, half length, shift; frame height; core and warmth of the light
VERSIONS = {
    "large": (1024, 400, DEEP, (0.88, 1.0), (0.275, 0.43), (0.125, 1.25, 0.04), 2.2, 0.30, 0.30),
    "medium": (480, 400, VIVID, (0.90, 1.0), (0.30, 0.44), (0.155, 1.235, 0.035), 2.13, 0.12, 0.24),
    "small": (320, 400, VIVID, (0.92, 1.0), (0.33, 0.46), (0.175, 1.22, 0.03), 2.10, 0.0, 0.16),
}


def linear(hex_colour):
    channels = (int(hex_colour[i : i + 2], 16) / 255 for i in (1, 3, 5))
    return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in channels)


class Nodes:
    """A material's or world's node tree, emptied and easy to add to."""

    def __init__(self, tree):
        self.tree = tree
        tree.nodes.clear()

    def add(self, kind, values=None, **settings):
        node = self.tree.nodes.new("ShaderNode" + kind)
        for key, value in settings.items():
            setattr(node, key, value)
        for key, value in (values or {}).items():
            node.inputs[key].default_value = value
        return node

    def link(self, *chain):
        for source, target in zip(chain, chain[1:]):
            self.tree.links.new(source, target)

    def ramp(self, stops, ease=False):
        node = self.add("ValToRGB")
        node.color_ramp.interpolation = "EASE" if ease else "LINEAR"
        elements = node.color_ramp.elements
        while len(elements) < len(stops):
            elements.new(0.5)
        for element, (position, colour) in zip(elements, stops):
            element.position = position
            element.color = (*linear(colour), 1)
        return node


def add_object(name, points, faces, material, smooth=False):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata([tuple(map(float, p)) for p in points], [], faces)
    if smooth:
        mesh.polygons.foreach_set("use_smooth", [True] * len(mesh.polygons))
    mesh.materials.append(material)
    thing = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(thing)
    return thing


def new_material(name):
    material = bpy.data.materials.new(name)
    return material, Nodes(material.node_tree)


def superellipse(angles, half_width, half_height, power):
    c, s = np.cos(angles), np.sin(angles)
    r = (np.abs(c / half_width) ** power + np.abs(s / half_height) ** power) ** (-1 / power)
    return np.stack([r * c, r * s], -1)


def glass_zero(outer, hole, steps=960, around=192):
    """The solid between two superellipses: a slab with a flat face and round edges."""
    angles = np.linspace(0, 2 * np.pi, steps, endpoint=False)
    outside, inside = superellipse(angles, *outer, 2.35), superellipse(angles, *hole, 2.2)
    turn = np.linspace(0, 2 * np.pi, around, endpoint=False)
    c, s = np.cos(turn), np.sin(turn)
    across, height = (np.sign(v) * np.abs(v) ** (2 / 3.4) for v in (c, s))
    points = np.zeros((steps, around, 3))
    points[..., :2] = ((outside + inside) / 2)[:, None] + ((outside - inside) / 2)[:, None] * across[None, :, None]
    points[..., 2] = 0.24 * height
    at = lambda i, j: (i % steps) * around + j % around
    faces = [(at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)) for i in range(steps) for j in range(around)]

    material, n = new_material("glass")
    shader = n.add(
        "BsdfPrincipled",
        {
            "Base Color": (1, 1, 1, 1),
            "Transmission Weight": 1,
            "Roughness": 0,
            "IOR": 1.47,
            "Transmission Dispersion Scale": 0.6,
            "Transmission Dispersion Abbe Number": 20,
        },
    )
    n.link(shader.outputs[0], n.add("OutputMaterial").inputs[0])
    add_object("zero", points.reshape(-1, 3), faces, material, smooth=True)


def streak(half_width, half_length, shift, core):
    """The light: amber where it comes in, red where it leaves, brighter along its middle."""
    turn = np.linspace(0, np.pi, 96)
    end = [(half_width * math.cos(a), half_length - half_width + half_width * math.sin(a), 0) for a in turn]
    points = end + [(-x, -y, 0) for x, y, _ in end]

    material, n = new_material("light")
    place = n.add("SeparateXYZ")
    n.link(n.add("TexCoord").outputs["Object"], place.inputs[0])
    along = n.add("MapRange", {1: -half_length, 2: half_length})
    colours = n.ramp([(0, "#FFB01F"), (0.5, "#FF6E12"), (1, "#FF3414")])
    n.link(place.outputs["Y"], along.inputs[0])
    n.link(along.outputs[0], colours.inputs[0])
    aside = n.add("Math", operation="ABSOLUTE")
    middle = n.add("MapRange", {1: half_width, 2: 0, 4: core}, interpolation_type="SMOOTHERSTEP")
    n.link(place.outputs["X"], aside.inputs[0])
    n.link(aside.outputs[0], middle.inputs[0])
    mix = n.add("Mix", {7: (*linear("#FFD37A"), 1)}, data_type="RGBA")
    n.link(middle.outputs[0], mix.inputs["Factor"])
    n.link(colours.outputs[0], mix.inputs[6])
    shine = n.add("Emission")
    n.link(mix.outputs[2], shine.inputs[0])
    n.link(shine.outputs[0], n.add("OutputMaterial").inputs[0])

    light = add_object("streak", points, [tuple(range(len(points)))], material)
    light.location = (*(shift * UP), -0.36)
    light.rotation_euler = (0, 0, ANGLE)


def panel(name, position, width, height, colour, strength, soft=True):
    """A studio light. Only its reflection on the glass is seen."""
    from mathutils import Vector

    material, n = new_material(name)
    shine = n.add("Emission", {0: (*colour, 1), 1: strength})
    surface = n.add("OutputMaterial").inputs[0]
    if soft:
        place = n.add("Mapping", {"Scale": (2 / width, 2 / height, 1)})
        distance = n.add("VectorMath", operation="LENGTH")
        fade = n.add("MapRange", {1: 1, 2: 0.35}, interpolation_type="SMOOTHERSTEP")
        mix = n.add("MixShader")
        n.link(n.add("TexCoord").outputs["Object"], place.inputs[0])
        n.link(place.outputs[0], distance.inputs[0])
        n.link(distance.outputs["Value"], fade.inputs[0])
        n.link(fade.outputs[0], mix.inputs[0])
        n.link(n.add("BsdfTransparent").outputs[0], mix.inputs[1])
        n.link(shine.outputs[0], mix.inputs[2])
        n.link(mix.outputs[0], surface)
    else:
        n.link(shine.outputs[0], surface)
    x, y = width / 2, height / 2
    light = add_object(name, [(-x, -y, 0), (x, -y, 0), (x, y, 0), (-x, y, 0)], [(0, 1, 2, 3)], material)
    light.location = position
    light.rotation_euler = (-Vector(position)).to_track_quat("Z", "Y").to_euler()
    light.visible_camera = light.visible_shadow = False
    light.visible_transmission = not soft


def behind(colours, warmth, size=8.0, pixels=1024):
    """What the glass looks through to: light coming from the lower right, deep blue
    on the left, and warmed next to the streak."""
    line = (np.arange(pixels) + 0.5) / pixels * size - size / 2
    x, y = np.meshgrid(line, line)
    gathered = 0.6 * np.exp(-(((x + 0.30) / 0.55) ** 2 + ((y - 0.72) / 0.32) ** 2))
    value = np.clip((x * 0.55 - y * 0.95) / 2.4 * 0.8 + 0.4 + gathered, 0, 1)
    stops, table = (0, 0.3, 0.62, 1), np.array([linear(c) for c in colours])
    rgb = np.stack([np.interp(value, stops, table[:, k]) for k in range(3)], -1)
    glow = warmth * np.exp(-((np.abs(x * UP[1] - y * UP[0]) / 0.22) ** 2))[..., None]
    rgba = np.ones((pixels, pixels, 4), np.float32)
    rgba[..., :3] = rgb * (1 - glow) + np.array(linear("#FF5A3C")) * glow

    image = bpy.data.images.new("behind", pixels, pixels, float_buffer=True)
    image.colorspace_settings.name = "Linear Rec.709"
    image.pixels.foreach_set(rgba.ravel())
    image.update()
    material, n = new_material("behind")
    place = n.add("Mapping", {"Location": (0.5, 0.5, 0), "Scale": (1 / size, 1 / size, 1)})
    picture = n.add("TexImage", image=image, extension="EXTEND")
    shine = n.add("Emission")
    n.link(n.add("TexCoord").outputs["Object"], place.inputs[0])
    n.link(place.outputs[0], picture.inputs[0])
    n.link(picture.outputs[0], shine.inputs[0])
    n.link(shine.outputs[0], n.add("OutputMaterial").inputs[0])
    h = size / 2
    card = add_object("behind", [(-h, -h, 0), (h, -h, 0), (h, h, 0), (-h, h, 0)], [(0, 1, 2, 3)], material)
    card.location.z = -2
    card.visible_camera = card.visible_shadow = False


def surroundings(colours):
    """The room the edges of the glass reflect: dark below, white above."""
    world = bpy.data.worlds.new("room")
    bpy.context.scene.world = world
    n = Nodes(world.node_tree)
    split = n.add("SeparateXYZ")
    height = n.add("MapRange", {1: -1, 2: 1})
    stops = [(0, "#01020A"), (0.3, colours[0]), (0.55, colours[1]), (0.78, colours[2]), (1, "#FFFFFF")]
    ramp, room = n.ramp(stops, ease=True), n.add("Background")
    n.link(n.add("TexCoord").outputs["Generated"], split.inputs[0])
    n.link(split.outputs["Y"], height.inputs[0])
    n.link(height.outputs[0], ramp.inputs[0])
    n.link(ramp.outputs[0], room.inputs[0])
    n.link(room.outputs[0], n.add("OutputWorld").inputs[0])


def render(name):
    size, samples, colours, outer, hole, light, frame, core, warmth = VERSIONS[name]
    bpy.ops.wm.read_factory_settings(use_empty=True)
    surroundings(colours)
    behind(colours, warmth)
    panel("key", (-3, 4, 4), 4.2, 2.0, (1, 1, 1), 10)
    panel("top", (-0.6, 5, 1.4), 6.0, 1.0, (1, 1, 1), 7)
    panel("fill", (4.5, -3.2, 1.6), 3.2, 3.2, (0.85, 0.93, 1), 2.5)
    panel("dark", (-5, -1, 0.8), 1.5, 5.0, linear(colours[0]), 0.2, soft=False)
    glass_zero(outer, hole)
    streak(*light, core)

    scene = bpy.context.scene
    camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
    bpy.context.collection.objects.link(camera)
    camera.location.z = 10
    camera.data.type, camera.data.ortho_scale = "ORTHO", frame
    scene.camera = camera
    scene.render.engine = "CYCLES"
    cycles = scene.cycles
    cycles.samples, cycles.use_denoising, cycles.denoiser = samples, True, "OPENIMAGEDENOISE"
    cycles.max_bounces = cycles.transmission_bounces = cycles.transparent_max_bounces = 24
    cycles.glossy_bounces, cycles.blur_glossy, cycles.sample_clamp_indirect = 12, 0, 8
    scene.render.film_transparent = True
    scene.render.resolution_x = scene.render.resolution_y = size
    scene.view_settings.view_transform = "Standard"
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(HERE / f"{name}.png")
    bpy.ops.render.render(write_still=True)


for version in sys.argv[1:] or VERSIONS:
    render(version)
