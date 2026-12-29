//! A battle in a small picture inside of a menu, without the HUD.

use toki_sim::{BattleCamera, BattleWorld};

use crate::Renderer;
use crate::loading::LoadingTime;
use crate::options::Demonstration;

/// Draws a battle of its own beside the main renderer, on the same graphics
/// card. The game's shaders are only ready once: the display borrows them
/// while it works.
pub struct Display {
    renderer: Renderer,
    picture: wgpu::Texture,
}

impl Display {
    /// For the panel of a [`Demonstration`] on the screen of `main`.
    pub fn new(main: &Renderer) -> Self {
        let (width, height) = Demonstration::picture_size(main.size());
        let renderer = main.beside(width, height);
        Self {
            picture: renderer.create_picture(wgpu::TextureUsages::TEXTURE_BINDING),
            renderer,
        }
    }

    /// Does something with the display's renderer, such as loading its battle.
    pub fn with<T>(&mut self, main: &mut Renderer, work: impl FnOnce(&mut Renderer) -> T) -> T {
        std::mem::swap(&mut main.game_shaders, &mut self.renderer.game_shaders);
        let result = work(&mut self.renderer);
        std::mem::swap(&mut main.game_shaders, &mut self.renderer.game_shaders);
        result
    }

    /// Draws a frame of the battle, which the menu of `main` shows from then on.
    pub fn draw(&mut self, main: &mut Renderer, world: &BattleWorld, camera: &BattleCamera) {
        let (width, height) = Demonstration::picture_size(main.size());
        if self.renderer.size() != (width, height) {
            self.renderer.resize(width, height);
            self.picture = (self.renderer).create_picture(wgpu::TextureUsages::TEXTURE_BINDING);
        }
        let picture = self.picture.clone();
        self.with(main, |renderer| {
            renderer.draw(&picture, world, camera, 0, LoadingTime::default());
        });
        main.show_display(Some(&picture));
    }
}
