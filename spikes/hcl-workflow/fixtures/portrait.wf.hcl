variable "shoot" { default = "card" }

source "folder" "card" {
  path = var.shoot
  glob = "*.CR3"
}

build "portrait_batch" {
  sources = ["source.folder.card"]

  step "raw" "develop" {
    recipe = file("recipes/portrait-warm.raw.hcl")
    output = "${var.shoot}/developed"
  }

  step "raster" "retouch" {
    recipe = file("recipes/skin-cleanup.raster.hcl")
    on_failure {
      restart { attempts = 2 }
    }
  }

  pause "review" {
    message = "Approve the retouched set in the asset browser"
  }

  step "generative" "background" {
    prompt = "soft studio backdrop, warm grey"
    seed   = 4417
  }

  post-processor "export" {
    preset = "jpeg-2048-srgb"
    policy = ["web_safe"]
  }

  post-processor "checksum" {}
}

policy "web_safe" {
  rule "srgb"   { condition = output.color_space == "sRGB" }
  rule "no_gps" { condition = !output.exif.has_gps }
  rule "size"   { condition = output.width <= 2048 && output.height <= 2048 }
}
