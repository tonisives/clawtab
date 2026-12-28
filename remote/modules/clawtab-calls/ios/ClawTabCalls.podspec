Pod::Spec.new do |s|
  s.name = 'ClawTabCalls'
  s.version = '1.0.0'
  s.summary = 'Calls from agents'
  s.description = 'Rings through CallKit and runs the conversation on the phone: microphone, speech to text and voice.'
  s.license = 'MIT'
  s.author = 'ClawTab'
  s.homepage = 'https://clawtab.cc'
  s.platforms = { :ios => '17.0' }
  s.swift_version = '5.9'
  s.source = { :git => 'https://github.com/tgs-space/clawtab.git' }
  s.static_framework = true
  s.dependency 'ExpoModulesCore'
  s.dependency 'FluidAudio', '0.18.8'
  s.frameworks = 'AVFoundation', 'CallKit', 'PushKit'
  s.source_files = '**/*.swift'
end
