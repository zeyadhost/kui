// Vulkan compute compositor. Only a checked snapshot of each guest frame
// is visible to the shader. No guest-provided handles or executable code.
#pragma once
#include <algorithm>
#include <cstdint>

#include "compose.spv.h"
#include <cstdio>
#include <cstring>
#include <stdexcept>
#include <vector>
#include <vulkan/vulkan.h>

static void check(VkResult result) {
    if (result != VK_SUCCESS)
        throw std::runtime_error("Vulkan error " + std::to_string(result));
}

#ifdef KUI_GPU_PROFILE
#include <chrono>
using Ns = uint64_t;
inline Ns stamp() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(
               std::chrono::steady_clock::now().time_since_epoch())
        .count();
}
struct Probe {
    Ns start, ready, finish, end, gpu;
};
inline Probe trace;
#endif

class Compositor {
#ifdef KUI_GPU_PROFILE
    VkQueryPool stamps{};
    double nsPerTick = 0;
    uint64_t timestampMask = 0;
#endif
    VkInstance instance{};
    VkPhysicalDevice gpu{};
    VkDevice device{};
    VkQueue queue{};
    uint32_t family{};
    VkCommandPool pool{};
    VkCommandBuffer cmd{};
    VkDescriptorPool descriptors{};
    VkDescriptorSetLayout layout{};
    VkPipelineLayout pipelineLayout{};
    VkDescriptorSet set{};
    VkPipeline pipeline{};
    struct Storage {
        VkBuffer buffer{};
        VkDeviceMemory memory{};
        void *data{};
    } input, output;

    // A GLES request can overwrite the shared result between desktop frames.
    // Keep the last complete scanout private, and read only changed rectangles
    // from the mapped Vulkan buffer. Each 16x16 workgroup appends one flag.
    std::vector<uint32_t> scanout, dirty;

    void readback(uint32_t w, uint32_t h, uint32_t *result) {
        auto pixels = static_cast<const uint32_t *>(output.data);
        const unsigned cols = (w + 15) / 16, rows = (h + 15) / 16;
        dirty.resize(cols * rows);
        memcpy(dirty.data(), pixels + w * h, dirty.size() * sizeof(uint32_t));
        scanout.resize(w * h);
        for (unsigned y = 0; y < rows; ++y) {
            const auto *flags = dirty.data() + y * cols;
            for (unsigned x = 0; x < cols;) {
                if (!flags[x]) {
                    ++x;
                    continue;
                }
                const unsigned left = x * 16;
                while (x < cols && flags[x])
                    ++x;
                const unsigned width = std::min(w, x * 16) - left;
                for (unsigned row = y * 16; row < std::min(h, y * 16 + 16); ++row) {
                    const unsigned i = row * w + left;
                    memcpy(scanout.data() + i, pixels + i, width * sizeof(uint32_t));
                }
            }
        }
        memcpy(result, scanout.data(), scanout.size() * sizeof(uint32_t));
    }

    void allocate(Storage &s, size_t bytes, unsigned binding) {
        VkBufferCreateInfo b{VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
        b.size = bytes;
        b.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT;
        check(vkCreateBuffer(device, &b, nullptr, &s.buffer));
        VkMemoryRequirements req;
        vkGetBufferMemoryRequirements(device, s.buffer, &req);
        VkPhysicalDeviceMemoryProperties props;
        vkGetPhysicalDeviceMemoryProperties(gpu, &props);
        const auto flags =
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT;
        unsigned i = 0;
        for (; i < props.memoryTypeCount; i++)
            if ((req.memoryTypeBits & (1u << i)) &&
                (props.memoryTypes[i].propertyFlags & flags) == flags)
                break;
        if (i == props.memoryTypeCount)
            throw std::runtime_error("No coherent Vulkan memory");
        VkMemoryAllocateInfo alloc{VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
        alloc.allocationSize = req.size;
        alloc.memoryTypeIndex = i;
        check(vkAllocateMemory(device, &alloc, nullptr, &s.memory));
        check(vkBindBufferMemory(device, s.buffer, s.memory, 0));
        check(vkMapMemory(device, s.memory, 0, bytes, 0, &s.data));
        VkDescriptorBufferInfo info{s.buffer, 0, bytes};
        VkWriteDescriptorSet write{VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
        write.dstSet = set;
        write.dstBinding = binding;
        write.descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER;
        write.descriptorCount = 1;
        write.pBufferInfo = &info;
        vkUpdateDescriptorSets(device, 1, &write, 0, nullptr);
    }

  public:
    static constexpr size_t maxWords = 6 * 1024 * 1024 - 1024, maxPixels = 2 * 1024 * 1024;
    Compositor() {
        VkInstanceCreateInfo init{VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
        check(vkCreateInstance(&init, nullptr, &instance));
        uint32_t count = 0;
        check(vkEnumeratePhysicalDevices(instance, &count, nullptr));
        std::vector<VkPhysicalDevice> devices(count);
        check(vkEnumeratePhysicalDevices(instance, &count, devices.data()));
        for (auto candidate : devices) {
            VkPhysicalDeviceProperties p;
            vkGetPhysicalDeviceProperties(candidate, &p);
            if (p.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU)
                continue;
            vkGetPhysicalDeviceQueueFamilyProperties(candidate, &count, nullptr);
            std::vector<VkQueueFamilyProperties> families(count);
            vkGetPhysicalDeviceQueueFamilyProperties(candidate, &count, families.data());
            for (family = 0; family < count; family++)
                if (families[family].queueFlags & VK_QUEUE_COMPUTE_BIT)
                    break;
            if (family == count)
                continue;
            gpu = candidate;
#ifdef KUI_GPU_PROFILE
            nsPerTick = p.limits.timestampPeriod;
            if (!families[family].timestampValidBits)
                throw std::runtime_error("Vulkan timestamp unsupported");
            timestampMask = UINT64_MAX >> (64 - families[family].timestampValidBits);
#endif
            fprintf(stderr, "Vulkan compositor %s [%04x:%04x]\n", p.deviceName, p.vendorID,
                    p.deviceID);
            break;
        }
        if (!gpu)
            throw std::runtime_error("No hardware Vulkan compute device");
        float priority = 1;
        VkDeviceQueueCreateInfo q{VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
        q.queueFamilyIndex = family;
        q.queueCount = 1;
        q.pQueuePriorities = &priority;
        VkDeviceCreateInfo d{VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO};
        d.queueCreateInfoCount = 1;
        d.pQueueCreateInfos = &q;
        check(vkCreateDevice(gpu, &d, nullptr, &device));
        vkGetDeviceQueue(device, family, 0, &queue);
#ifdef KUI_GPU_PROFILE
        VkQueryPoolCreateInfo qi{VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO};
        qi.queryType = VK_QUERY_TYPE_TIMESTAMP;
        qi.queryCount = 2;
        check(vkCreateQueryPool(device, &qi, nullptr, &stamps));
#endif
        VkCommandPoolCreateInfo cp{VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
        cp.queueFamilyIndex = family;
        cp.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
        check(vkCreateCommandPool(device, &cp, nullptr, &pool));
        VkCommandBufferAllocateInfo ca{VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
        ca.commandPool = pool;
        ca.commandBufferCount = 1;
        check(vkAllocateCommandBuffers(device, &ca, &cmd));
        VkDescriptorSetLayoutBinding bindings[2]{};
        for (unsigned i = 0; i < 2; i++)
            bindings[i] = {i, VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1, VK_SHADER_STAGE_COMPUTE_BIT,
                           nullptr};
        VkDescriptorSetLayoutCreateInfo sl{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
        sl.bindingCount = 2;
        sl.pBindings = bindings;
        check(vkCreateDescriptorSetLayout(device, &sl, nullptr, &layout));
        VkDescriptorPoolSize size{VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 2};
        VkDescriptorPoolCreateInfo dp{VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
        dp.maxSets = 1;
        dp.poolSizeCount = 1;
        dp.pPoolSizes = &size;
        check(vkCreateDescriptorPool(device, &dp, nullptr, &descriptors));
        VkDescriptorSetAllocateInfo da{VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
        da.descriptorPool = descriptors;
        da.descriptorSetCount = 1;
        da.pSetLayouts = &layout;
        check(vkAllocateDescriptorSets(device, &da, &set));
        allocate(input, maxWords * 4, 0);
        // At most 256 workgroups per axis for the 4096-pixel dimension cap.
        allocate(output, (maxPixels + 256 * 256) * sizeof(uint32_t), 1);
        VkPipelineLayoutCreateInfo pl{VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
        pl.setLayoutCount = 1;
        pl.pSetLayouts = &layout;
        check(vkCreatePipelineLayout(device, &pl, nullptr, &pipelineLayout));
        VkShaderModuleCreateInfo sm{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
        sm.codeSize = sizeof(compose);
        sm.pCode = compose;
        VkShaderModule module;
        check(vkCreateShaderModule(device, &sm, nullptr, &module));
        VkComputePipelineCreateInfo pi{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
        pi.layout = pipelineLayout;
        pi.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
        pi.stage.module = module;
        pi.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
        pi.stage.pName = "main";
        check(vkCreateComputePipelines(device, VK_NULL_HANDLE, 1, &pi, nullptr, &pipeline));
        vkDestroyShaderModule(device, module, nullptr);
    }

    bool draw(const uint32_t *scene, size_t length, uint32_t *result) {
        if (length < 512 || length > maxWords)
            return false;
        memcpy(input.data, scene, length * 4);
        auto s = static_cast<uint32_t *>(input.data);
        uint32_t w = s[0], h = s[1];
        if (!w || !h || w > 4096 || h > 4096 || w * h > maxPixels || s[2] > 64 ||
            512 + w * h > length)
            return false;
        for (unsigned i = 0; i < s[2]; i++) {
            auto r = s + 4 + i * 5;
            if (r[0] >= w || r[1] >= h || r[2] > w - r[0] || r[3] > h - r[1] || r[4] > length ||
                r[2] * r[3] > length - r[4])
                return false;
        }
#ifdef KUI_GPU_PROFILE
        trace.ready = stamp();
#endif
        // The previous linear pixel array is valid only at the same length.
        // Override the reserved header word in our snapshot, never trust the guest.
        s[3] = scanout.size() != w * h;
        VkCommandBufferBeginInfo begin{VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        check(vkBeginCommandBuffer(cmd, &begin));
#ifdef KUI_GPU_PROFILE
        vkCmdResetQueryPool(cmd, stamps, 0, 2);
        vkCmdWriteTimestamp(cmd, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, stamps, 0);
#endif
        vkCmdBindPipeline(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);
        vkCmdBindDescriptorSets(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipelineLayout, 0, 1, &set, 0,
                                nullptr);
        vkCmdDispatch(cmd, (w + 15) / 16, (h + 15) / 16, 1);
        VkMemoryBarrier barrier{VK_STRUCTURE_TYPE_MEMORY_BARRIER};
        barrier.srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT;
        barrier.dstAccessMask = VK_ACCESS_HOST_READ_BIT | VK_ACCESS_SHADER_READ_BIT;
        vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                             VK_PIPELINE_STAGE_HOST_BIT | VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0,
                             1, &barrier, 0, nullptr, 0, nullptr);
#ifdef KUI_GPU_PROFILE
        vkCmdWriteTimestamp(cmd, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, stamps, 1);
#endif
        check(vkEndCommandBuffer(cmd));
        VkSubmitInfo submit{VK_STRUCTURE_TYPE_SUBMIT_INFO};
        submit.commandBufferCount = 1;
        submit.pCommandBuffers = &cmd;
        check(vkQueueSubmit(queue, 1, &submit, VK_NULL_HANDLE));
        check(vkQueueWaitIdle(queue));
#ifdef KUI_GPU_PROFILE
        trace.finish = stamp();
#endif
        readback(w, h, result);
#ifdef KUI_GPU_PROFILE
        trace.end = stamp();
        uint64_t t[2]{};
        check(vkGetQueryPoolResults(device, stamps, 0, 2, sizeof t, t, 8,
                                    VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT));
        trace.gpu = ((t[1] - t[0]) & timestampMask) * nsPerTick;
#endif
        return true;
    }
    ~Compositor() {
#ifdef KUI_GPU_PROFILE
        vkDestroyQueryPool(device, stamps, nullptr);
#endif
        vkDestroyPipeline(device, pipeline, nullptr);
        vkDestroyPipelineLayout(device, pipelineLayout, nullptr);
        vkDestroyDescriptorPool(device, descriptors, nullptr);
        vkDestroyDescriptorSetLayout(device, layout, nullptr);
        vkDestroyCommandPool(device, pool, nullptr);
        for (Storage s : {input, output}) {
            vkUnmapMemory(device, s.memory);
            vkDestroyBuffer(device, s.buffer, nullptr);
            vkFreeMemory(device, s.memory, nullptr);
        }
        vkDestroyDevice(device, nullptr);
        vkDestroyInstance(instance, nullptr);
    }
};
