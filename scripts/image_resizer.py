"""This resizes all images within the static/uploads to a 512 by 512 or lower resolution to reduce file size in static/uploads and uploads/profiles

uv run python scripts/image_resizer.py from the root of the repository

In an update anything that is in static/uploads/[team | player]-[hash] is already compressed to 512x512 or lower so they will not be touched
Another script should be written such that all images follow the above format for consistent but that requires DB edits

THIS IS DESTRUCTIVE as it crops and resizes images and replaces them
"""

import glob
import math
import os

import PIL
from PIL import Image, ImageOps

# set this for the desired size of images in static
DESIRED_IMAGE_SIZE = 512


def main():
    images = []

    # uploads folder
    images.extend(resize_dir("static/uploads/*"))
    images.extend(resize_dir("static/uploads/profiles/*"))

    for image, path in images:
        print("overwriting ", path)
        print(image.mode)

        # some jpegs have transparency
        # so save tmp to .png and then mv over to .jpg to convserve file name
        if path.endswith(".jpg") and image.mode in ("RGBA", "P"):
            image.save(path, "PNG")
        else:
            image.save(path)


def resize_dir(dir_path: str) -> list[tuple[Image, str]]:
    images = []
    for fp in glob.glob(dir_path):
        if not os.path.isfile(fp):
            continue
        try:
            img = Image.open(fp)
            ImageOps.exif_transpose(img, in_place=True)
        except PIL.UnidentifiedImageError:
            print(fp, "is not a valid image")
            continue

        try:
            val = resize_image(img, fp)
            if val is not None:
                images.append(val)
        except ResizeExecption:
            print(f"Image {fp} could not be resized abborting process")
            exit(-1)

    return images

def resize_image(image: Image, path: str) -> tuple[Image, str] | None:
    width, height = image.size
    diff = abs(width - height)

    if width == height and height <= DESIRED_IMAGE_SIZE and width <= DESIRED_IMAGE_SIZE:
        return None

    # insure that image is always sqaure
    if diff % 2 == 1:
        offset = 1
    else:
        offset = 0

    if width > height:
        res = image.crop((diff // 2, 0, width - (diff // 2) - offset, height))
    else:
        res = image.crop((0, diff // 2, width, height - (diff // 2) - offset))

    new_width, new_height = res.size

    # 99% sure this is unreachable but I want to be safe
    if not new_width == new_height:
        raise ResizeExecption("Image could not be made sqaure")
    if new_width > DESIRED_IMAGE_SIZE:
        res = res.resize((DESIRED_IMAGE_SIZE, DESIRED_IMAGE_SIZE))

    print(res.size)
    return (res, path)


class ResizeExecption(Exception):
    def __init__(self, message: str):
        self.message = message
        super().__init__(self.message)


if __name__ == "__main__":
    main()
