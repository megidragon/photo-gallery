"""Genera assets/icono.ico y assets/icono.png (requiere Pillow)."""
from PIL import Image, ImageDraw, ImageFilter
import os

S = 1024  # se dibuja grande y se reduce para suavizar bordes
here = os.path.dirname(os.path.abspath(__file__))

def gradient(size, top, bottom):
    img = Image.new("RGB", (1, size))
    for y in range(size):
        t = y / (size - 1)
        img.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    return img.resize((size, size))

def rounded_mask(size, box, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius, fill=255)
    return m

icon = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# Fondo: cuadrado redondeado con degradado violeta -> coral
bg = gradient(S, (88, 70, 230), (245, 95, 130)).convert("RGBA")
icon.paste(bg, (0, 0), rounded_mask(S, (40, 40, S - 40, S - 40), 210))

# Sombra de la foto
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
ImageDraw.Draw(shadow).rounded_rectangle((190, 262, 834, 800), 70, fill=(20, 10, 60, 130))
icon = Image.alpha_composite(icon, shadow.filter(ImageFilter.GaussianBlur(26)))

# Marco blanco de la foto
d = ImageDraw.Draw(icon)
d.rounded_rectangle((180, 232, 844, 772), 72, fill=(255, 255, 255, 255))

# Interior de la foto: cielo, sol y montañas
inner_box = (226, 278, 798, 726)
photo = gradient(S, (120, 200, 255), (255, 214, 170)).convert("RGBA")
pd = ImageDraw.Draw(photo)
pd.ellipse((590, 340, 720, 470), fill=(255, 244, 190, 255))
pd.polygon([(226, 726), (430, 440), (560, 620), (640, 726)], fill=(64, 80, 190, 255))
pd.polygon([(430, 726), (640, 520), (798, 680), (798, 726)], fill=(40, 52, 140, 255))
pd.polygon([(430, 440), (392, 494), (430, 512), (462, 486)], fill=(240, 244, 255, 255))
icon.paste(photo, (0, 0), rounded_mask(S, inner_box, 36))

sizes = [256, 128, 64, 48, 32, 24, 16]
icon.resize((256, 256), Image.LANCZOS).save(os.path.join(here, "icono.png"))
icon.save(os.path.join(here, "icono.ico"), sizes=[(s, s) for s in sizes])
print("ok")
