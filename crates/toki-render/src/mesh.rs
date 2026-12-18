use bytemuck::{Pod, Zeroable};
use glam::Mat4;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

impl Vertex {
    pub const ATTRIBS: [wgpu::VertexAttribute; 2] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3];

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct InstanceRaw {
    pub model: [[f32; 4]; 4],
    pub color: [f32; 4],
}

impl InstanceRaw {
    pub const ATTRIBS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4,
        6 => Float32x4,
    ];

    pub fn new(transform: Mat4, color: [f32; 4]) -> Self {
        Self {
            model: transform.to_cols_array_2d(),
            color,
        }
    }

    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }
}

/// Unit cube centered at the origin (`[-0.5, 0.5]^3`) with flat face normals.
pub fn unit_cube() -> (&'static [Vertex], &'static [u16]) {
    const VERTICES: &[Vertex] = &[
        // +Z front
        Vertex { position: [-0.5, -0.5, 0.5], normal: [0.0, 0.0, 1.0] },
        Vertex { position: [0.5, -0.5, 0.5], normal: [0.0, 0.0, 1.0] },
        Vertex { position: [0.5, 0.5, 0.5], normal: [0.0, 0.0, 1.0] },
        Vertex { position: [-0.5, 0.5, 0.5], normal: [0.0, 0.0, 1.0] },
        // -Z back
        Vertex { position: [0.5, -0.5, -0.5], normal: [0.0, 0.0, -1.0] },
        Vertex { position: [-0.5, -0.5, -0.5], normal: [0.0, 0.0, -1.0] },
        Vertex { position: [-0.5, 0.5, -0.5], normal: [0.0, 0.0, -1.0] },
        Vertex { position: [0.5, 0.5, -0.5], normal: [0.0, 0.0, -1.0] },
        // +X right
        Vertex { position: [0.5, -0.5, 0.5], normal: [1.0, 0.0, 0.0] },
        Vertex { position: [0.5, -0.5, -0.5], normal: [1.0, 0.0, 0.0] },
        Vertex { position: [0.5, 0.5, -0.5], normal: [1.0, 0.0, 0.0] },
        Vertex { position: [0.5, 0.5, 0.5], normal: [1.0, 0.0, 0.0] },
        // -X left
        Vertex { position: [-0.5, -0.5, -0.5], normal: [-1.0, 0.0, 0.0] },
        Vertex { position: [-0.5, -0.5, 0.5], normal: [-1.0, 0.0, 0.0] },
        Vertex { position: [-0.5, 0.5, 0.5], normal: [-1.0, 0.0, 0.0] },
        Vertex { position: [-0.5, 0.5, -0.5], normal: [-1.0, 0.0, 0.0] },
        // +Y top
        Vertex { position: [-0.5, 0.5, 0.5], normal: [0.0, 1.0, 0.0] },
        Vertex { position: [0.5, 0.5, 0.5], normal: [0.0, 1.0, 0.0] },
        Vertex { position: [0.5, 0.5, -0.5], normal: [0.0, 1.0, 0.0] },
        Vertex { position: [-0.5, 0.5, -0.5], normal: [0.0, 1.0, 0.0] },
        // -Y bottom
        Vertex { position: [-0.5, -0.5, -0.5], normal: [0.0, -1.0, 0.0] },
        Vertex { position: [0.5, -0.5, -0.5], normal: [0.0, -1.0, 0.0] },
        Vertex { position: [0.5, -0.5, 0.5], normal: [0.0, -1.0, 0.0] },
        Vertex { position: [-0.5, -0.5, 0.5], normal: [0.0, -1.0, 0.0] },
    ];

    const INDICES: &[u16] = &[
        0, 1, 2, 2, 3, 0, // front
        4, 5, 6, 6, 7, 4, // back
        8, 9, 10, 10, 11, 8, // right
        12, 13, 14, 14, 15, 12, // left
        16, 17, 18, 18, 19, 16, // top
        20, 21, 22, 22, 23, 20, // bottom
    ];

    (VERTICES, INDICES)
}
