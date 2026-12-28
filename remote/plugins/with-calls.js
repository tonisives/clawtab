// CocoaPods has no current FluidAudio release, so the version ClawTabCalls asks for comes from its tag.
const { withPodfile } = require("expo/config-plugins");

const POD = "  pod 'FluidAudio', :git => 'https://github.com/FluidInference/FluidAudio.git', :tag => 'v0.18.8'";
// Its podspec leaves out the package name that its "package" functions need.
const PACKAGE_NAME = `    installer.pods_project.targets.select { |target| target.name == 'FluidAudio' }.each do |target|
      target.build_configurations.each { |configuration| configuration.build_settings['SWIFT_PACKAGE_NAME'] = 'FluidAudio' }
    end`;

module.exports = (config) =>
  withPodfile(config, (config) => {
    const { contents } = config.modResults;
    if (contents.includes(POD)) return config;
    config.modResults.contents = [
      ["  use_expo_modules!", POD],
      ["  post_install do |installer|", PACKAGE_NAME],
    ].reduce((podfile, [line, added]) => {
      if (!podfile.includes(line)) throw new Error(`Could not find ${line.trim()} in the Podfile`);
      return podfile.replace(line, `${line}\n${added}`);
    }, contents);
    return config;
  });
