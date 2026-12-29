//! Textures of the game's files on the graphics card.

use std::borrow::Cow;

use toki_formats::dds::{DdsFormat, DdsImage};

/// Lets the card read the game's compressed textures, if it can.
pub(crate) const COMPRESSION: wgpu::Features = wgpu::Features::TEXTURE_COMPRESSION_BC;

/// An image of a single colour, for what has no texture.
pub(crate) fn plain(rgba: [u8; 4]) -> DdsImage {
    DdsImage {
        format: DdsFormat::Rgba8,
        width: 1,
        height: 1,
        mips: vec![rgba.to_vec()],
    }
}

/// The format on the card, with raw (not sRGB-decoded) values. None if the image has to be decoded
/// first.
fn gpu_format(device: &wgpu::Device, image: &DdsImage) -> Option<wgpu::TextureFormat> {
    let format = match image.format {
        DdsFormat::Rgba8 => return Some(wgpu::TextureFormat::Rgba8Unorm),
        DdsFormat::Bgra8 => return Some(wgpu::TextureFormat::Bgra8Unorm),
        DdsFormat::Bc1 => wgpu::TextureFormat::Bc1RgbaUnorm,
        DdsFormat::Bc2 => wgpu::TextureFormat::Bc2RgbaUnorm,
        DdsFormat::Bc3 => wgpu::TextureFormat::Bc3RgbaUnorm,
        DdsFormat::Bc5 => wgpu::TextureFormat::Bc5RgUnorm,
        // Decoded it is grey, and on the card it would be red.
        DdsFormat::Bc4 => return None,
    };
    let is_whole = image.width.is_multiple_of(4) && image.height.is_multiple_of(4);
    (is_whole && device.features().contains(COMPRESSION)).then_some(format)
}

/// Uploads an image with its mip chain. With `srgb` the default view decodes the colours; views in
/// the format without the suffix read the raw values.
pub(crate) fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    image: &DdsImage,
    srgb: bool,
) -> wgpu::Texture {
    upload_layers(device, queue, label, std::slice::from_ref(image), srgb)
}

/// Uploads six cubemap faces as raw (not sRGB-decoded) values.
pub(crate) fn upload_cube(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    faces: &[DdsImage],
) -> wgpu::TextureView {
    let faces = &faces[..6];
    let texture = upload_layers(device, queue, "environment-cube", faces, false);
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}

/// The layers have the same size, format and number of mips.
fn upload_layers(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    label: &str,
    layers: &[DdsImage],
    srgb: bool,
) -> wgpu::Texture {
    let first = &layers[0];
    let known = gpu_format(device, first);
    let raw = known.unwrap_or(wgpu::TextureFormat::Rgba8Unorm);
    let raw_view = [raw];
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: first.width.max(1),
            height: first.height.max(1),
            depth_or_array_layers: layers.len() as u32,
        },
        mip_level_count: first.mips.len().max(1) as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: if srgb { raw.add_srgb_suffix() } else { raw },
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: if srgb { &raw_view } else { &[] },
        texture_binding_view_dimension: None,
    });
    for (layer, image) in layers.iter().enumerate() {
        let image = match known {
            Some(_) => Cow::Borrowed(image),
            None => Cow::Owned(image.decode().into()),
        };
        write_mips(queue, &texture, layer as u32, &image);
    }
    texture
}

/// Puts another image of the same size and format into a texture of [`upload`]. Returns whether
/// it could.
pub(crate) fn replace(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    image: &DdsImage,
) -> bool {
    let known = gpu_format(device, image);
    let format = known.unwrap_or(wgpu::TextureFormat::Rgba8Unorm);
    let fits = texture.width() == image.width.max(1)
        && texture.height() == image.height.max(1)
        && texture.mip_level_count() as usize == image.mips.len().max(1)
        && texture.format().remove_srgb_suffix() == format;
    if fits {
        let image = match known {
            Some(_) => Cow::Borrowed(image),
            None => Cow::Owned(image.decode().into()),
        };
        write_mips(queue, texture, 0, &image);
    }
    fits
}

fn write_mips(queue: &wgpu::Queue, texture: &wgpu::Texture, layer: u32, image: &DdsImage) {
    let block_bytes = image.format.block_bytes() as u32;
    for (level, texels) in image.mips.iter().enumerate() {
        let (width, height) = image.level_size(level);
        // Small mips still take whole blocks.
        let (width, height, row, rows) = if block_bytes > 0 {
            let (across, down) = (width.div_ceil(4), height.div_ceil(4));
            (across * 4, down * 4, across * block_bytes, down)
        } else {
            (width, height, width * 4, height)
        };
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(rows),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }
}
