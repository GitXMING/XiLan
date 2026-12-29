use std::sync::Mutex;

use windows::Foundation::{IPropertyValue, IPropertyValueStatics, Size};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionEffectBrush, CompositionEffectSourceParameter, CompositionRoundedRectangleGeometry,
    Compositor, ContainerVisual, SpriteVisual, Visual,
};
use windows::Win32::Foundation::{E_INVALIDARG, E_POINTER, HMODULE, HWND, POINT, SIZE};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1CreateFactory, ID2D1DeviceContext, ID2D1Factory1,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::core::{
    BOOL, Error, GUID, HSTRING, IInspectable, Interface, PCWSTR, Result, implement,
};
use windows_numerics::{Vector2, Vector3};

use crate::monitor::MetricsSnapshot;
use crate::state::ThemeMode;

use super::d2d::{Foreground, Scene};
use super::{Action, Frame, Rect};

pub struct Composition {
    hwnd: HWND,
    target: DesktopWindowTarget,
    root: ContainerVisual,
    backdrop: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    transparency_enabled: bool,
    foreground: SpriteVisual,
    surface: ICompositionDrawingSurfaceInterop,
    painter: Foreground,
    backdrop_bounds: Option<(Rect, f32)>,
    opacity: f32,
    _compositor: Compositor,
}

impl Composition {
    pub fn has_backdrop(&self) -> bool {
        self.transparency_enabled && self.backdrop.is_some()
    }

    pub fn new(hwnd: HWND, width: i32, height: i32, transparency_enabled: bool) -> Result<Self> {
        let host_backdrop = enable_host_backdrop(hwnd);
        let compositor = Compositor::new()?;
        let root = compositor.CreateContainerVisual()?;
        let children = root.Children()?;
        let foreground = compositor.CreateSpriteVisual()?;
        foreground.SetSize(Vector2 {
            X: width as f32,
            Y: height as f32,
        })?;
        let interop: ICompositorInterop = compositor.cast()?;
        let factory =
            unsafe { D2D1CreateFactory::<ID2D1Factory1>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let device = create_d3d_device()?;
        let dxgi: IDXGIDevice = device.cast()?;
        let graphics = unsafe { interop.CreateGraphicsDevice(&factory.CreateDevice(&dxgi)?)? };
        let surface = graphics.CreateDrawingSurface(
            Size {
                Width: width as f32,
                Height: height as f32,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        foreground.SetBrush(&compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
        children.InsertAtTop(&foreground)?;
        let painter = Foreground::new()?;
        let surface = surface.cast()?;
        let desktop: ICompositorDesktopInterop = compositor.cast()?;
        let target = unsafe { desktop.CreateDesktopWindowTarget(hwnd, true)? };
        let mut composition = Self {
            hwnd,
            _compositor: compositor,
            target,
            root,
            backdrop: None,
            transparency_enabled,
            foreground,
            surface,
            painter,
            backdrop_bounds: None,
            opacity: 1.0,
        };
        composition.target.SetRoot(&composition.root)?;
        if transparency_enabled {
            composition.attach_backdrop(host_backdrop);
        }
        Ok(composition)
    }

    fn attach_backdrop(&mut self, host_backdrop: Result<()>) {
        if let Err(error) = host_backdrop {
            report_backdrop_failure("DwmSetWindowAttribute(DWMWA_USE_HOSTBACKDROPBRUSH)", &error);
            return;
        }
        let backdrop = (|| {
            let (visual, geometry) = create_backdrop(&self._compositor)?;
            self.root.Children()?.InsertAtBottom(&visual)?;
            Ok((visual, geometry))
        })();
        match backdrop {
            Ok(backdrop) => {
                self.backdrop = Some(backdrop);
                self.backdrop_bounds = None;
            }
            Err(error) => {
                report_backdrop_failure("creating or attaching HostBackdropBrush", &error)
            }
        }
    }

    pub fn set_transparency_enabled(&mut self, enabled: bool) -> Result<()> {
        if self.transparency_enabled == enabled {
            return Ok(());
        }
        if let Some((visual, _)) = &self.backdrop {
            visual.SetIsVisible(enabled)?;
        } else if enabled {
            self.attach_backdrop(enable_host_backdrop(self.hwnd));
        }
        self.transparency_enabled = enabled;
        Ok(())
    }

    pub fn resize(&mut self, width: i32, height: i32) -> Result<()> {
        unsafe {
            self.surface.Resize(SIZE {
                cx: width,
                cy: height,
            })?
        };
        self.foreground.SetSize(Vector2 {
            X: width as f32,
            Y: height as f32,
        })
    }

    pub fn draw(
        &mut self,
        frame: Frame,
        metrics: &MetricsSnapshot,
        theme: ThemeMode,
        scale: f32,
        hover: Option<Action>,
    ) -> Result<()> {
        if frame.opacity != self.opacity {
            self.root.SetOpacity(frame.opacity)?;
            self.opacity = frame.opacity;
        }
        if self.backdrop_bounds != Some((frame.shape, scale)) {
            if let Some((visual, geometry)) = &self.backdrop {
                let shape = frame.shape;
                let size = Vector2 {
                    X: shape.w * scale,
                    Y: shape.h * scale,
                };
                let radius = shape.radius * scale;
                visual.SetOffset(Vector3 {
                    X: shape.x * scale,
                    Y: shape.y * scale,
                    Z: 0.0,
                })?;
                visual.SetSize(size)?;
                geometry.SetSize(size)?;
                geometry.SetCornerRadius(Vector2 {
                    X: radius,
                    Y: radius,
                })?;
            }
            self.backdrop_bounds = Some((frame.shape, scale));
        }
        let mut offset = POINT::default();
        let context: ID2D1DeviceContext = unsafe { self.surface.BeginDraw(None, &mut offset)? };
        let result = self.painter.draw(
            &context,
            Vector2 {
                X: offset.x as f32,
                Y: offset.y as f32,
            },
            &Scene {
                frame,
                metrics,
                theme,
                scale,
                hover,
                blurred: self.has_backdrop(),
            },
        );
        drop(context);
        let completed = unsafe { self.surface.EndDraw() };
        result.and(completed)
    }
}

impl Drop for Composition {
    fn drop(&mut self) {
        let _ = self.target.SetRoot(None::<&Visual>);
        let _ = self.target.Close();
        let _ = self._compositor.Close();
    }
}

fn create_d3d_device() -> Result<ID3D11Device> {
    let create = |driver| {
        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        device.ok_or_else(|| Error::from_hresult(E_POINTER))
    };
    // The foreground is a small 2D surface. WARP keeps vendor driver allocations
    // out of the process while the backdrop remains hardware-composited by Windows.
    create(D3D_DRIVER_TYPE_WARP).or_else(|_| create(D3D_DRIVER_TYPE_HARDWARE))
}

fn enable_host_backdrop(hwnd: HWND) -> Result<()> {
    let enabled = BOOL(1);
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_HOSTBACKDROPBRUSH,
            (&enabled as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        )
    }
}

fn report_backdrop_failure(api: &str, error: &Error) {
    let message = HSTRING::from(format!(
        "XiLan: {api} failed (HRESULT 0x{:08X}). Using the frosted tint.\n",
        error.code().0 as u32,
    ));
    unsafe { OutputDebugStringW(&message) };
}

fn create_backdrop(
    compositor: &Compositor,
) -> Result<(SpriteVisual, CompositionRoundedRectangleGeometry)> {
    let backdrop = compositor.CreateHostBackdropBrush()?;
    let source: IGraphicsEffectSource =
        CompositionEffectSourceParameter::Create(&HSTRING::from("Backdrop"))?.cast()?;
    let properties: IPropertyValueStatics =
        unsafe { RoGetActivationFactory(&HSTRING::from("Windows.Foundation.PropertyValue"))? };
    let blur: IGraphicsEffect = NativeEffect::new(
        CLSID_D2D1GaussianBlur,
        source,
        vec![
            box_property(&properties, Property::Single(10.0))?,
            box_property(&properties, Property::UInt32(1))?,
            box_property(&properties, Property::UInt32(1))?,
        ],
    )
    .into();
    let saturation: IGraphicsEffect = NativeEffect::new(
        CLSID_D2D1Saturation,
        blur.cast()?,
        vec![box_property(&properties, Property::Single(1.42))?],
    )
    .into();
    let brush: CompositionEffectBrush =
        compositor.CreateEffectFactory(&saturation)?.CreateBrush()?;
    brush.SetSourceParameter(&HSTRING::from("Backdrop"), &backdrop)?;
    let visual = compositor.CreateSpriteVisual()?;
    let geometry = compositor.CreateRoundedRectangleGeometry()?;
    let clip = compositor.CreateGeometricClipWithGeometry(&geometry)?;
    visual.SetClip(&clip)?;
    visual.SetBrush(&brush)?;
    Ok((visual, geometry))
}

// Take a factory reference from this apartment. Composition can be recreated
// after the previous apartment has released its WinRT servers.
enum Property {
    Single(f32),
    UInt32(u32),
}

fn box_property(factory: &IPropertyValueStatics, property: Property) -> Result<IPropertyValue> {
    let mut object = std::ptr::null_mut();
    let vtable = factory.vtable();
    unsafe {
        match property {
            Property::Single(value) => (vtable.CreateSingle)(factory.as_raw(), value, &mut object),
            Property::UInt32(value) => (vtable.CreateUInt32)(factory.as_raw(), value, &mut object),
        }
        .ok()?;
        let inspectable: IInspectable = windows_core::Type::from_abi(object)?;
        inspectable.cast()
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct NativeEffect {
    id: GUID,
    source: IGraphicsEffectSource,
    properties: Vec<IPropertyValue>,
    name: Mutex<HSTRING>,
}

impl NativeEffect {
    fn new(id: GUID, source: IGraphicsEffectSource, properties: Vec<IPropertyValue>) -> Self {
        Self {
            id,
            source,
            properties,
            name: Mutex::default(),
        }
    }
}

impl IGraphicsEffectSource_Impl for NativeEffect_Impl {}

impl IGraphicsEffect_Impl for NativeEffect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self
            .name
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone())
    }

    fn SetName(&self, value: &HSTRING) -> Result<()> {
        *self.name.lock().unwrap_or_else(|error| error.into_inner()) = value.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for NativeEffect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if index.is_null() || mapping.is_null() {
            return Err(Error::from_hresult(E_POINTER));
        }
        let name = unsafe { name.to_string() }.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        let property = match name.as_str() {
            "StandardDeviation" | "Saturation" => 0,
            "Optimization" if self.id == CLSID_D2D1GaussianBlur => 1,
            "BorderMode" if self.id == CLSID_D2D1GaussianBlur => 2,
            _ => return Err(Error::from_hresult(E_INVALIDARG)),
        };
        unsafe {
            *index = property;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        self.properties
            .get(index as usize)
            .cloned()
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(Error::from_hresult(E_INVALIDARG))
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}
